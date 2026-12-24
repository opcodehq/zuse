//! Unsent drafts on disk, so one survives a quit, a crash, a closed window
//! and a workspace switch.
//!
//! ```text
//! <data dir>/drafts/<account>/<workspace>/<chat>/draft.json    text, files, settings
//!                                               /<sha256>      a copy of a pasted file
//!                                        /<chat>-<uuid>/       a second draft of it
//!
//! send ─▶ the draft's folder goes with its DraftTake ─▶ message saved: deleted
//!   │                                               └─▶ not sent: back in the draft, then deleted
//!   └─ the next draft of the chat gets a folder of its own
//!
//! send to a cloud chat ─▶ sending.json written into the folder: one write, and
//!     the folder is the message, no draft, from then on ─▶ handed to this
//!     computer's engine (the same id is the same message) ─▶ folder deleted
//!   └─ the app quit in between: the next run hands it over again
//! ```
//!
//! A file attached from this computer is kept by path and content hash, never
//! copied; only bytes with no file behind them (a pasted image) are. Back
//! after a restart, a file that is gone or has changed stays on the draft as
//! missing and says why. Nothing here knows how a message is sent: a draft
//! taken for a send stays on disk until its [`DraftTake`] is dropped or
//! settled, whatever is written after it. Drafts of one chat that a crash left
//! apart come back as one.
//!
//! Kept like the workspace snapshots (`state/foreground.rs`): per account and
//! workspace, private to the user, and deleted when the account signs out or
//! loses the workspace.
//!
//! This is the app's own store, not one of the engine's: a draft must be
//! readable before an engine is attached, and the engine may be another
//! computer that is asleep. See `internal-docs/foundation/
//! one-workspace-binding-and-uploads.md`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Weak;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use gpui::{App, Context, Entity, Image, Task};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::draft_store::{self, CarriedDraft, DraftStore, DraftTake, Held};
use super::{Composer, ComposerList};
use crate::appshots::{AccessibilitySnapshot, CapturedAppshot};
use crate::attachments::{
    AttachmentContent, MissingFile, MissingReason, StagedAttachment, format_by_extension,
};
use crate::pickers::DraftSettings;
use crate::state::AppState;
use zuse_protocol::methods::outbox;

const DIRECTORY: &str = "drafts";
const FILE: &str = "draft.json";
/// What a cloud chat is sent, once the draft in this folder became a message.
const SENDING: &str = "sending.json";
/// The message's files, beside it.
const SENT_FILES: &str = "out";
const VERSION: u32 = 1;
const CANVAS: &str = "canvas-";
/// How long typing goes on before it is saved.
/// How often the start looks for this computer's engine.
const ENGINE_LOOK: Duration = Duration::from_secs(1);
const SAVE_AFTER: Duration = Duration::from_millis(500);
const MAX_RECORD_BYTES: u64 = 16 * 1024 * 1024;
/// The pasted files one draft keeps copies of; the rest come back as missing.
const MAX_COPIED_BYTES: u64 = 96 * 1024 * 1024;
/// Every draft together. The oldest go first.
const MAX_DRAFTS: usize = 300;
const MAX_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
const MAX_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// The one store of this app, whichever composer a draft is in.
struct DraftDisk {
    root: PathBuf,
    shared: Arc<Shared>,
    /// New-chat drafts some composer has open, so no other one offers them.
    claimed: HashSet<PathBuf>,
    /// Folders of drafts out for a send, and which send. No draft is read
    /// from or written to one.
    out: HashMap<PathBuf, u64>,
    /// Accounts whose drafts this run opened.
    accounts: HashSet<String>,
    sequence: u64,
    /// The messages an earlier run left here are being handed over.
    handing_left: bool,
}

impl gpui::Global for DraftDisk {}

#[derive(Default)]
struct Shared {
    /// The newest changes each draft's folder saw: one that runs late never
    /// undoes a newer one. Held while a change is made.
    done: Mutex<HashMap<PathBuf, Done>>,
    /// Accounts and workspaces that left, and when: what was saved for them
    /// before that is gone and stays gone.
    forgotten: Mutex<Vec<(PathBuf, u64)>>,
    /// Content hashes by file id and size: a file is hashed once, not on
    /// every pause in typing.
    hashes: Mutex<HashMap<(String, usize), String>>,
}

/// The newest changes made to a folder.
#[derive(Clone, Copy, Default)]
struct Done {
    /// To the draft in it.
    draft: u64,
    /// That made the draft a message.
    message: u64,
}

impl Done {
    fn newest(self) -> u64 {
        self.draft.max(self.message)
    }
}

impl Shared {
    /// Whether what `folder` held at `sequence` was forgotten since.
    fn forgot(&self, folder: &Path, sequence: u64) -> bool {
        lock(&self.forgotten)
            .iter()
            .any(|(gone, at)| *at > sequence && folder.starts_with(gone))
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Keep drafts under `data_dir` from now on.
pub(crate) fn init(data_dir: &Path, cx: &mut App) {
    let root = data_dir.join(DIRECTORY);
    let shared = Arc::new(Shared::default());
    cx.set_global(DraftDisk {
        root: root.clone(),
        shared: shared.clone(),
        claimed: HashSet::new(),
        out: HashMap::new(),
        accounts: HashSet::new(),
        sequence: 0,
        handing_left: false,
    });
    cx.background_executor()
        .spawn(async move { sweep(&root, &shared, std::time::SystemTime::now()) })
        .detach();
    // What an earlier run left goes out whether or not its chat is opened.
    let executor = cx.background_executor().clone();
    cx.spawn(async move |cx| {
        while !cx.update(hand_over_left) {
            executor.timer(ENGINE_LOOK).await;
        }
    })
    .detach();
}

/// Whose drafts they are: an account's (empty when signed out) in one of its
/// workspaces, on `computer` when that isn't this one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Home {
    account: String,
    workspace: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    computer: String,
}

/// The home of the drafts of `state`'s chats, once it is known. `None` too
/// when the account lost access to the workspace.
pub(crate) fn home_of(state: &Entity<AppState>, cx: &App) -> Option<Home> {
    let read = state.read(cx);
    if read.workspace_content_revoked {
        return None;
    }
    if let Some(home) = &read.draft_home {
        return Some(home.clone());
    }
    read.workspace_identity()?;
    let account = read.cloud_user_id();
    Some(Home {
        account: account.unwrap_or_default().to_owned(),
        workspace: match account {
            Some(_) => crate::state::workspace_name(read.cloud_organization_id()),
            None => "local".into(),
        },
        // An engine in WSL is the same computer whether or not Windows runs
        // one beside it.
        computer: if crate::computers::is_this_computer(state.entity_id(), cx)
            && read
                .engine()
                .is_none_or(|engine| engine.wsl_only().is_none())
        {
            String::new()
        } else {
            read.local_device_id.clone()?
        },
    })
}

/// The account signed in on this computer, after every account status: the
/// drafts of one that left go with it.
pub(crate) fn account_is(user: Option<&str>, cx: &mut App) {
    let Some(disk) = cx.try_global::<DraftDisk>() else {
        return;
    };
    let gone: Vec<String> = disk
        .accounts
        .iter()
        .filter(|account| !account.is_empty() && Some(account.as_str()) != user)
        .cloned()
        .collect();
    for account in gone {
        let disk = cx.global_mut::<DraftDisk>();
        disk.accounts.remove(&account);
        let folder = disk.root.join(hashed(&account));
        forget(folder, cx);
    }
}

/// Delete every draft under `folder`, and whatever is still being saved.
fn forget(folder: PathBuf, cx: &mut App) {
    let disk = cx.global_mut::<DraftDisk>();
    disk.sequence += 1;
    let sequence = disk.sequence;
    disk.claimed.retain(|claimed| !claimed.starts_with(&folder));
    disk.out.retain(|out, _| !out.starts_with(&folder));
    let shared = disk.shared.clone();
    lock(&shared.forgotten).push((folder.clone(), sequence));
    cx.background_executor()
        .spawn(async move {
            let done = lock(&shared.done);
            for draft in draft_folders(&folder) {
                // Saved since: the account is back.
                if done
                    .get(&draft)
                    .is_some_and(|done| done.newest() > sequence)
                {
                    continue;
                }
                if let Err(error) = remove(&draft) {
                    tracing::warn!(%error, "a draft of a former account wasn't removed");
                }
            }
        })
        .detach();
}

/// The drafts anywhere under `folder`.
fn draft_folders(folder: &Path) -> Vec<PathBuf> {
    let (mut drafts, mut open) = (Vec::new(), vec![(folder.to_owned(), 0)]);
    while let Some((folder, depth)) = open.pop() {
        let mut inside = Vec::new();
        let mut files = false;
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => inside.push(entry.path()),
                _ => files = true,
            }
        }
        // A folder a crash left empty is a draft's too.
        if files || (inside.is_empty() && depth > 0) {
            drafts.push(folder);
        } else if depth < 3 {
            open.extend(inside.into_iter().map(|folder| (folder, depth + 1)));
        }
    }
    drafts
}

/// What the drafts of one profile know of their files on disk.
#[derive(Default)]
pub(super) struct Kept {
    home: Option<Home>,
    /// When it opened: forgetting its account later ends it.
    opened: u64,
    places: HashMap<String, Place>,
    /// Drafts out for a send.
    out: Vec<Out>,
    /// The draft last in front, for bringing its settings back with it.
    front: Option<String>,
}

/// The copy on disk of a draft taken for a send.
#[derive(Clone, Debug)]
pub(super) struct KeptTake {
    folder: PathBuf,
    send: u64,
}

struct Out {
    kept: KeptTake,
    take: Weak<()>,
    /// Its message is being saved elsewhere, whether or not this composer is
    /// still there.
    handing: bool,
}

#[derive(Default)]
struct Place {
    /// Its folder, once it has one.
    folder: Option<PathBuf>,
    /// Folders whose drafts joined this one: gone once it is saved.
    joined: Vec<PathBuf>,
    /// The read under way. Until it ends nothing is saved over the file.
    reading: Option<u64>,
    /// What the file holds.
    saved: Option<Look>,
    settings: Option<DraftSettings>,
}

/// A draft at a glance: whether it changed since it was saved.
#[derive(Clone, PartialEq)]
struct Look {
    text: String,
    files: Vec<(String, Option<u32>, usize)>,
    captures: Vec<String>,
    settings: Option<DraftSettings>,
}

impl Look {
    fn of(held: &Held, settings: Option<DraftSettings>) -> Self {
        Self {
            text: held.text.to_owned(),
            files: held
                .files
                .iter()
                .map(|file| (file.id.clone(), file.mention, file.bytes().len()))
                .collect(),
            captures: held.captures.iter().map(|shot| shot.id.clone()).collect(),
            settings,
        }
    }
}

impl Kept {
    /// A canvas draft got another key; a read under way follows it.
    pub(super) fn rekey(&mut self, from: &str, to: &str) {
        if let Some(place) = self.places.remove(from) {
            self.places.insert(to.to_owned(), place);
        }
        if self.front.as_deref() == Some(from) {
            self.front = Some(to.to_owned());
        }
    }
}

fn is_canvas(key: &str) -> bool {
    key.is_empty() || key.starts_with("cloud-canvas:")
}

fn hashed(name: &str) -> String {
    format!("{:x}", Sha256::digest(name.as_bytes()))
}

// ---------------------------------------------------------------------------
// The files
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    version: u32,
    home: Home,
    /// The chat it is written in; empty for a new chat.
    chat: String,
    saved_at: chrono::DateTime<chrono::Utc>,
    text: String,
    #[serde(default)]
    files: Vec<FileRecord>,
    #[serde(default)]
    captures: Vec<CaptureRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    settings: Option<DraftSettings>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileRecord {
    id: String,
    name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mention: Option<u32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    checkpoint: bool,
    /// The image format's extension, for an image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    image: Option<String>,
    sha256: String,
    size: u64,
    /// The local file it is; without one, a copy lies beside the record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    path: Option<PathBuf>,
    /// It had no local file and was too large to copy.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    not_kept: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CaptureRecord {
    id: String,
    app_name: String,
    bundle_identifier: Option<String>,
    window_title: Option<String>,
    accessibility_version: u32,
    accessibility: String,
    accessibility_truncated: bool,
    dimensions: Option<(u32, u32)>,
    captured_at: chrono::DateTime<chrono::Utc>,
    screenshot: FileRecord,
}

/// One change to a draft's folder.
struct Change {
    folder: PathBuf,
    sequence: u64,
    what: What,
}

enum What {
    Write {
        home: Home,
        chat: String,
        text: String,
        files: Vec<(StagedAttachment, String)>,
        captures: Vec<CapturedAppshot>,
        settings: Option<DraftSettings>,
        /// Folders whose content it has from now on.
        joined: Vec<PathBuf>,
    },
    Remove,
    /// The draft becomes `send`, whose files are at `from` until then.
    Message {
        send: Box<outbox::Send>,
        from: Vec<PathBuf>,
    },
}

impl Change {
    fn run(self, shared: &Shared) -> std::io::Result<()> {
        let mut done = lock(&shared.done);
        let made = done.get(&self.folder).copied().unwrap_or_default();
        let late = match self.what {
            What::Remove => made.newest() >= self.sequence,
            // The draft is there for its message to be one again.
            What::Write { .. } => made.draft >= self.sequence,
            What::Message { .. } => false,
        };
        if late {
            let draft = &mut done.entry(self.folder).or_default().draft;
            *draft = self.sequence.max(*draft);
            return Ok(());
        }
        if shared.forgot(&self.folder, self.sequence) {
            return match self.what {
                What::Message { .. } => Err(std::io::Error::other("its account signed out")),
                _ => Ok(()),
            };
        }
        match self.what {
            What::Remove => remove(&self.folder)?,
            What::Message { send, from } => {
                write_message(&self.folder, &send, &from)?;
                done.entry(self.folder).or_default().message = self.sequence;
                return Ok(());
            }
            What::Write {
                home,
                chat,
                text,
                files,
                captures,
                settings,
                joined,
            } => {
                make_private(&self.folder)?;
                let mut copies = Copies {
                    folder: &self.folder,
                    shared,
                    bytes: 0,
                    names: HashSet::new(),
                };
                let files = files
                    .iter()
                    .map(|(file, name)| copies.record(file, name))
                    .collect::<std::io::Result<_>>()?;
                let captures = captures
                    .iter()
                    .map(|shot| {
                        Ok(CaptureRecord {
                            id: shot.id.clone(),
                            app_name: shot.app_name.clone(),
                            bundle_identifier: shot.bundle_identifier.clone(),
                            window_title: shot.window_title.clone(),
                            accessibility_version: shot.accessibility.format_version,
                            accessibility: shot.accessibility.content.clone(),
                            accessibility_truncated: shot.accessibility.truncated,
                            dimensions: shot.screenshot_dimensions,
                            captured_at: shot.captured_at,
                            screenshot: copies.record(&shot.screenshot, &shot.screenshot.name)?,
                        })
                    })
                    .collect::<std::io::Result<_>>()?;
                let record = serde_json::to_vec(&Record {
                    version: VERSION,
                    home,
                    chat,
                    saved_at: chrono::Utc::now(),
                    text,
                    files,
                    captures,
                    settings,
                })?;
                crate::computers::saved::write_private(&self.folder, FILE, &record)?;
                // The record no longer names the copies of removed files.
                for entry in std::fs::read_dir(&self.folder)?.flatten() {
                    let name = entry.file_name();
                    if name != FILE
                        && name != SENDING
                        && !copies.names.contains(&*name.to_string_lossy())
                    {
                        let _ = std::fs::remove_file(entry.path());
                    }
                }
                for folder in joined {
                    let made = done.entry(folder.clone()).or_default();
                    if made.newest() >= self.sequence {
                        continue;
                    }
                    made.draft = self.sequence;
                    if let Err(error) = remove(&folder) {
                        tracing::warn!(%error, "a draft that joined another wasn't removed");
                    }
                }
            }
        }
        done.entry(self.folder).or_default().draft = self.sequence;
        Ok(())
    }
    fn removes(&self) -> bool {
        matches!(self.what, What::Remove)
    }
}

/// Make `changes`; the folders of those that failed. Nothing is removed after
/// a failed write: what it holds may be what couldn't be written.
fn run_all(mut changes: Vec<Change>, shared: &Shared) -> Vec<PathBuf> {
    changes.sort_by_key(Change::removes);
    let mut failed = Vec::new();
    for change in changes {
        let folder = change.folder.clone();
        if change.removes() && !failed.is_empty() {
            failed.push(folder);
        } else if let Err(error) = change.run(shared) {
            tracing::warn!(%error, "a draft wasn't saved");
            failed.push(folder);
        }
    }
    failed
}

struct Copies<'a> {
    folder: &'a Path,
    shared: &'a Shared,
    bytes: u64,
    names: HashSet<String>,
}

impl Copies<'_> {
    fn record(&mut self, file: &StagedAttachment, name: &str) -> std::io::Result<FileRecord> {
        let mut record = FileRecord {
            id: file.id.clone(),
            name: name.to_owned(),
            mention: file.mention,
            checkpoint: file.workspace_handoff,
            image: file
                .image()
                .map(|image| image.format.extension().to_owned()),
            sha256: String::new(),
            size: file.bytes().len() as u64,
            path: None,
            not_kept: false,
        };
        if let Some(missing) = file.missing() {
            record.image = missing.image.clone();
            record.sha256 = missing.sha256.clone();
            record.size = missing.size;
            record.path = missing.path.clone();
            record.not_kept = missing.why == MissingReason::NotKept;
            return Ok(record);
        }
        record.sha256 = lock(&self.shared.hashes)
            .entry((file.id.clone(), file.bytes().len()))
            .or_insert_with(|| crate::uploads::digest(file.bytes()))
            .clone();
        // A path JSON can't hold is copied like a pasted file.
        if let Some(path) = file
            .source
            .as_deref()
            .filter(|path| path.to_str().is_some())
        {
            record.path = Some(path.to_owned());
            return Ok(record);
        }
        if self.names.contains(&record.sha256) {
            return Ok(record);
        }
        if self.bytes + record.size > MAX_COPIED_BYTES {
            record.not_kept = true;
            return Ok(record);
        }
        let copy = self.folder.join(&record.sha256);
        if std::fs::metadata(&copy).map_or(true, |copy| copy.len() != record.size) {
            crate::computers::saved::write_private(self.folder, &record.sha256, file.bytes())?;
        }
        self.bytes += record.size;
        self.names.insert(record.sha256.clone());
        Ok(record)
    }
}

fn make_private(folder: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(folder)
}

fn remove(folder: &Path) -> std::io::Result<()> {
    // The record goes first: without it the rest is nothing.
    for gone in [
        std::fs::remove_file(folder.join(FILE)),
        std::fs::remove_dir_all(folder),
    ] {
        match gone {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(())
}

fn read_record(folder: &Path, home: &Home) -> Option<Record> {
    if folder.join(SENDING).exists() {
        // A message on its way: no draft.
        return None;
    }
    let path = folder.join(FILE);
    let metadata = std::fs::symlink_metadata(&path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_RECORD_BYTES {
        return None;
    }
    let record: Record = match serde_json::from_slice(&std::fs::read(&path).ok()?) {
        Ok(record) => record,
        Err(error) => {
            tracing::warn!(%error, "a saved draft can't be read");
            return None;
        }
    };
    (record.version == VERSION && record.home == *home).then_some(record)
}

fn restore_file(record: FileRecord, folder: &Path) -> StagedAttachment {
    let read = |path: &Path| match std::fs::metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Err(MissingReason::Gone),
        Err(_) => Err(MissingReason::Unreadable),
        Ok(metadata) if !metadata.is_file() || metadata.len() != record.size => {
            Err(MissingReason::Changed)
        }
        Ok(_) => match std::fs::read(path) {
            Err(_) => Err(MissingReason::Unreadable),
            Ok(bytes) if crate::uploads::digest(&bytes) != record.sha256 => {
                Err(MissingReason::Changed)
            }
            Ok(bytes) => Ok(bytes),
        },
    };
    let bytes = match &record.path {
        Some(path) => read(path),
        None if record.not_kept => Err(MissingReason::NotKept),
        None => read(&folder.join(&record.sha256)).map_err(|_| MissingReason::CopyLost),
    };
    let format = record
        .image
        .as_ref()
        .and_then(|extension| format_by_extension(&Path::new("image").with_extension(extension)));
    let (content, source) = match (bytes, format) {
        (Ok(bytes), Some(format)) => (
            AttachmentContent::Image(Arc::new(Image::from_bytes(format, bytes))),
            record.path,
        ),
        (Ok(bytes), None) => (AttachmentContent::File(Arc::new(bytes)), record.path),
        (Err(why), _) => (
            AttachmentContent::Missing(Arc::new(MissingFile {
                why,
                path: record.path,
                sha256: record.sha256,
                size: record.size,
                image: record.image,
            })),
            None,
        ),
    };
    StagedAttachment {
        id: record.id,
        name: record.name,
        content,
        mention: record.mention,
        workspace_handoff: record.checkpoint,
        source: source.map(Arc::from),
    }
}

/// A draft read back, on its way into a composer.
struct Found {
    folder: PathBuf,
    carried: CarriedDraft,
    settings: Option<DraftSettings>,
    /// Why files on it are missing.
    missing: Vec<String>,
    /// Folders that hold nothing it doesn't.
    copies: Vec<PathBuf>,
}

fn restore(record: Record, folder: PathBuf) -> Found {
    let mut files: Vec<StagedAttachment> = record
        .files
        .into_iter()
        .map(|file| restore_file(file, &folder))
        .collect();
    let mut captures = Vec::new();
    for shot in record.captures {
        let screenshot = restore_file(shot.screenshot, &folder);
        // A capture is its picture; without it a tile says what was here.
        if screenshot.missing().is_some() {
            files.push(screenshot);
            continue;
        }
        captures.push(CapturedAppshot {
            id: shot.id,
            app_name: shot.app_name,
            bundle_identifier: shot.bundle_identifier,
            window_title: shot.window_title,
            accessibility: AccessibilitySnapshot {
                format_version: shot.accessibility_version,
                content: shot.accessibility,
                truncated: shot.accessibility_truncated,
            },
            screenshot,
            screenshot_dimensions: shot.dimensions,
            app_icon: None,
            captured_at: shot.captured_at,
        });
    }
    Found {
        missing: files
            .iter()
            .filter_map(|file| Some(file.missing()?.why.sentence(&file.name)))
            .collect(),
        carried: CarriedDraft::restored(record.text, files, captures),
        settings: record.settings,
        copies: Vec::new(),
        folder,
    }
}

/// The newest new-chat draft in `workspace` that no composer has.
fn newest_canvas(workspace: &Path, home: &Home, claimed: &HashSet<PathBuf>) -> Option<Found> {
    let (record, folder) = std::fs::read_dir(workspace)
        .ok()?
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(CANVAS))
        .map(|entry| entry.path())
        .filter(|folder| !claimed.contains(folder))
        .filter_map(|folder| Some((read_record(&folder, home)?, folder)))
        .max_by_key(|(record, _)| record.saved_at)?;
    Some(restore(record, folder))
}

/// The folders of the chat whose own one is `folder`.
fn chat_folders(folder: &Path) -> Vec<PathBuf> {
    let name = folder.file_name().unwrap_or_default().to_string_lossy();
    let second = format!("{name}-");
    let beside = folder.parent().and_then(|all| std::fs::read_dir(all).ok());
    beside
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            let entry = entry.file_name();
            let entry = entry.to_string_lossy();
            entry == name || entry.starts_with(&second)
        })
        .map(|entry| entry.path())
        .collect()
}

/// A chat's drafts, oldest first: the one it had, and those a crash kept from
/// being sent. A copy of what a later one says too goes with it.
fn chat_drafts(folder: &Path, home: &Home, out: &HashSet<PathBuf>) -> Vec<Found> {
    let mut drafts: Vec<_> = chat_folders(folder)
        .into_iter()
        .filter(|folder| !out.contains(folder))
        .filter_map(|folder| Some((read_record(&folder, home)?, folder)))
        .collect();
    drafts.sort_by_key(|(record, _)| std::cmp::Reverse(record.saved_at));
    let mut kept: Vec<(Record, PathBuf)> = Vec::new();
    let mut copies = Vec::new();
    for (record, folder) in drafts {
        let same = |later: &Record| {
            let has = |id: &String| later.files.iter().any(|file| file.id == *id);
            draft_store::says(&later.text, &record.text)
                && record.files.iter().all(|file| has(&file.id))
                && record
                    .captures
                    .iter()
                    .all(|shot| later.captures.iter().any(|it| it.id == shot.id))
        };
        if kept.iter().any(|(later, _)| same(later)) {
            copies.push(folder);
        } else {
            kept.push((record, folder));
        }
    }
    let mut found: Vec<Found> = kept
        .into_iter()
        .rev()
        .map(|(record, folder)| restore(record, folder))
        .collect();
    if let Some(last) = found.last_mut() {
        last.copies = copies;
    }
    found
}

/// Drop drafts past their age and the oldest past the store's size.
fn sweep(root: &Path, shared: &Shared, now: std::time::SystemTime) {
    let mut drafts = Vec::new();
    for folder in draft_folders(root) {
        if folder.join(SENDING).exists() {
            continue;
        }
        let saved = std::fs::metadata(folder.join(FILE)).and_then(|file| file.modified());
        let bytes: u64 = std::fs::read_dir(&folder)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|file| Some(file.metadata().ok()?.len()))
            .sum();
        // A folder without a record is what a crash left mid-write.
        drafts.push((saved.unwrap_or(std::time::UNIX_EPOCH), bytes, folder));
    }
    drafts.sort_by_key(|(saved, ..)| std::cmp::Reverse(*saved));
    let mut total = 0;
    for (ix, (saved, bytes, folder)) in drafts.into_iter().enumerate() {
        total += bytes;
        let old = now.duration_since(saved).is_ok_and(|age| age > MAX_AGE);
        if !old && ix < MAX_DRAFTS && total <= MAX_TOTAL_BYTES {
            continue;
        }
        let done = lock(&shared.done);
        if done.contains_key(&folder) {
            continue; // Saved again since this run started.
        }
        tracing::info!(old, bytes, "an old draft leaves the disk");
        if let Err(error) = remove(&folder) {
            tracing::warn!(%error, "an old draft wasn't removed");
        }
    }
}

// ---------------------------------------------------------------------------
// The composer's side
// ---------------------------------------------------------------------------

/// The changes that bring the disk in step with `drafts`, and the drafts
/// whose files must be read before they can be written.
fn changes(
    drafts: &DraftStore,
    kept: &mut Kept,
    live: Option<(&str, &str)>,
    canvases: bool,
    disk: &mut DraftDisk,
) -> (Vec<Change>, Vec<String>) {
    let (mut changes, mut unread) = (Vec::new(), Vec::new());
    let Some(home) = kept.home.clone() else {
        return (changes, unread);
    };
    if disk.forgot(kept) {
        return (changes, unread);
    }
    let mut keys: HashSet<String> = drafts.keys().map(str::to_owned).collect();
    keys.extend(kept.places.keys().cloned());
    keys.extend(live.map(|(key, _)| key.to_owned()));
    for key in keys {
        if is_canvas(&key) && !canvases {
            continue;
        }
        let text = live
            .filter(|(front, _)| *front == key)
            .map(|(_, text)| text);
        let held = drafts.held(&key, text);
        let Some(place) = kept.places.get_mut(&key) else {
            if held.is_some() {
                unread.push(key);
            }
            continue;
        };
        if place.reading.is_some() {
            continue;
        }
        place.joined.retain(|it| !disk.out.contains_key(it));
        // Another composer showing this chat sent what was in it.
        if place
            .folder
            .as_ref()
            .is_some_and(|it| disk.out.contains_key(it))
        {
            place.folder = None;
            place.saved = None;
        }
        let what = match held {
            Some(held) => {
                let look = Look::of(&held, place.settings.clone());
                if place.saved.as_ref() == Some(&look) {
                    continue;
                }
                place.saved = Some(look);
                if place.folder.is_none() {
                    let folder = disk.folder(&home, &key);
                    disk.claimed.insert(folder.clone());
                    place.folder = Some(folder);
                }
                What::Write {
                    home: home.clone(),
                    chat: if is_canvas(&key) {
                        String::new()
                    } else {
                        key.clone()
                    },
                    text: held.text.to_owned(),
                    files: held
                        .files
                        .iter()
                        .map(|file| {
                            let name = drafts
                                .original_name(&file.id)
                                .map_or_else(|| file.name.clone(), ToString::to_string);
                            (file.clone(), name)
                        })
                        .collect(),
                    captures: held.captures.to_vec(),
                    settings: place.settings.clone(),
                    joined: std::mem::take(&mut place.joined),
                }
            }
            None => {
                place.saved = None;
                place.settings = None;
                let gone = place.folder.take().into_iter();
                for folder in gone.chain(std::mem::take(&mut place.joined)) {
                    disk.claimed.remove(&folder);
                    changes.push(disk.change(folder, What::Remove));
                }
                continue;
            }
        };
        if let Some(folder) = place.folder.clone() {
            changes.push(disk.change(folder, what));
        }
    }
    // A send that settled: gone, or back in a draft written above. One that
    // came back to a draft still being read waits for that.
    let reading = kept.places.values().any(|place| place.reading.is_some());
    if !reading && unread.is_empty() {
        kept.out.retain(|out| {
            if out.take.strong_count() > 0 {
                return true;
            }
            if disk.release(&out.kept) {
                changes.push(disk.change(out.kept.folder.clone(), What::Remove));
            }
            false
        });
    }
    (changes, unread)
}

/// The folder of `take`'s draft on disk, when it has one.
pub(super) fn folder_of(take: &DraftTake) -> Option<PathBuf> {
    take.kept.as_ref().map(|kept| kept.folder.clone())
}

/// The draft in `folder` becomes the message `send`: its files are copied
/// beside it and it is written in one step. Before that write the folder is
/// a draft, after it a message for this computer's engine, whenever the app
/// stops. A change of its folder like any other: one asked for earlier never
/// undoes it. Returns the message with its files where they are now.
pub(super) fn becomes_message(
    folder: &Path,
    mut send: outbox::Send,
    cx: &mut App,
) -> Task<std::io::Result<outbox::Send>> {
    let from = send_from(folder, &mut send);
    let disk = cx.global_mut::<DraftDisk>();
    let shared = disk.shared.clone();
    let what = What::Message {
        send: Box::new(send.clone()),
        from,
    };
    let change = disk.change(folder.to_owned(), what);
    cx.background_executor()
        .spawn(async move { change.run(&shared).map(|()| send) })
}

/// Point `send` at its files beside it in `folder`; where they are now.
fn send_from(folder: &Path, send: &mut outbox::Send) -> Vec<PathBuf> {
    let files = folder.join(SENT_FILES);
    let place = |(index, file): (usize, &mut outbox::LocalFile)| {
        let name = file.name.replace(['/', '\\'], "_");
        let to = files.join(format!("{index}-{name}"));
        std::mem::replace(&mut file.path, to.to_string_lossy().into_owned()).into()
    };
    send.files.iter_mut().enumerate().map(place).collect()
}

fn write_message(folder: &Path, send: &outbox::Send, from: &[PathBuf]) -> std::io::Result<()> {
    make_private(folder)?;
    if !from.is_empty() {
        make_private(&folder.join(SENT_FILES))?;
    }
    for (from, file) in from.iter().zip(&send.files) {
        // The copy made for this send moves here.
        if std::fs::rename(from, &file.path).is_err() {
            std::fs::copy(from, &file.path)?;
        }
    }
    let bytes = serde_json::to_vec(send)?;
    crate::computers::saved::write_private(folder, SENDING, &bytes)
}

/// The engine did not take the message in `folder`: it is a draft again.
pub(super) fn stays_draft(folder: PathBuf, cx: &mut App) -> Task<()> {
    let shared = cx.global::<DraftDisk>().shared.clone();
    cx.background_executor().spawn(async move {
        let _done = lock(&shared.done);
        let _ = std::fs::remove_file(folder.join(SENDING));
        let _ = std::fs::remove_dir_all(folder.join(SENT_FILES));
    })
}

/// The messages under `root` that no send of this run has.
fn left_messages(root: &Path, out: &HashSet<PathBuf>) -> Vec<(PathBuf, outbox::Send)> {
    draft_folders(root)
        .into_iter()
        .filter(|folder| !out.contains(folder))
        .filter_map(|folder| {
            let bytes = std::fs::read(folder.join(SENDING)).ok()?;
            match serde_json::from_slice(&bytes) {
                Ok(send) => Some((folder, send)),
                Err(error) => {
                    tracing::error!(%error, "a message left on this device can't be read");
                    None
                }
            }
        })
        .collect()
}

/// Hand this computer's engine the messages an earlier run wrote and could
/// not hand over before it stopped. Once per run, as soon as the engine is
/// there, with or without a window; the same id is the same message, however
/// often it is handed over. `false`: the engine is not there yet.
fn hand_over_left(cx: &mut App) -> bool {
    if !cx.has_global::<DraftDisk>() || cx.global::<DraftDisk>().handing_left {
        return true;
    }
    let Some(controller) = crate::computers::local_controller(cx) else {
        return false;
    };
    let disk = cx.global_mut::<DraftDisk>();
    disk.handing_left = true;
    let root = disk.root.clone();
    let out: HashSet<PathBuf> = disk.out.keys().cloned().collect();
    let executor = cx.background_executor().clone();
    cx.spawn(async move |cx| {
        let left = executor
            .spawn(async move { left_messages(&root, &out) })
            .await;
        for (folder, send) in left {
            let id = send.submit.message_id.clone();
            match crate::submit::hand_to_outbox(&controller, &executor, &send).await {
                Ok(()) => {
                    tracing::info!(message_id = %id, "a message an earlier run left was handed over");
                    cx.update(|cx| remove_soon(folder, cx));
                }
                // It stays a message: the next run hands it over.
                Err(error) => {
                    tracing::error!(message_id = %id, %error, "a message an earlier run left was not taken");
                }
            }
        }
    })
    .detach();
    true
}

/// The message of `take` is saved elsewhere: its draft leaves the disk now,
/// not at the next pause in typing, or a crash would bring back both. Its
/// composer may be gone by now.
pub(super) fn sent(take: &DraftTake, cx: &mut App) {
    let Some(kept) = &take.kept else { return };
    if !cx.has_global::<DraftDisk>() {
        return;
    }
    if cx.global_mut::<DraftDisk>().release(kept) {
        remove_soon(kept.folder.clone(), cx);
    }
}

/// The message in `folder` is the engine's now.
fn remove_soon(folder: PathBuf, cx: &mut App) {
    let disk = cx.global_mut::<DraftDisk>();
    let change = disk.change(folder, What::Remove);
    let shared = disk.shared.clone();
    cx.background_executor()
        .spawn(async move { run_all(vec![change], &shared) })
        .detach();
}

/// `take` was not sent and its composer is gone: whoever opens the chat next
/// finds it on disk.
pub(super) fn left(take: &DraftTake, cx: &mut App) {
    if let Some(kept) = &take.kept
        && cx.has_global::<DraftDisk>()
    {
        cx.global_mut::<DraftDisk>().release(kept);
    }
}

impl DraftDisk {
    fn workspace(&self, home: &Home) -> PathBuf {
        self.root
            .join(hashed(&home.account))
            .join(hashed(&home.workspace))
    }

    /// Whether the account behind `kept` left since it opened.
    fn forgot(&self, kept: &Kept) -> bool {
        kept.home
            .as_ref()
            .is_some_and(|home| self.shared.forgot(&self.workspace(home), kept.opened))
    }

    fn change(&mut self, folder: PathBuf, what: What) -> Change {
        self.sequence += 1;
        Change {
            folder,
            sequence: self.sequence,
            what,
        }
    }

    /// The send that had this folder is over. `false` when it was already.
    fn release(&mut self, kept: &KeptTake) -> bool {
        let had = self.out.get(&kept.folder) == Some(&kept.send);
        if had {
            self.out.remove(&kept.folder);
            self.claimed.remove(&kept.folder);
        }
        had
    }

    /// A folder for a new draft. A chat's follows from its key, so any later
    /// run finds it. A new chat has no lasting key: its folder is found by
    /// looking.
    fn folder(&self, home: &Home, key: &str) -> PathBuf {
        if is_canvas(key) {
            let name = format!("{CANVAS}{}", uuid::Uuid::new_v4());
            return self.workspace(home).join(name);
        }
        let own = self.chat_folder(home, key);
        // A message is in it: on its way, or left by an earlier run.
        if self.out.contains_key(&own) || own.join(SENDING).exists() {
            self.second_folder(home, key)
        } else {
            own
        }
    }
    fn chat_folder(&self, home: &Home, key: &str) -> PathBuf {
        self.workspace(home)
            .join(hashed(&format!("{}\n{key}", home.computer)))
    }
    fn second_folder(&self, home: &Home, key: &str) -> PathBuf {
        let mut name = self.chat_folder(home, key).into_os_string();
        name.push(format!("-{}", uuid::Uuid::new_v4()));
        name.into()
    }
}

impl Composer {
    fn draft_home(&self, cx: &App) -> Option<Home> {
        if self.cloud.read_only() {
            return None;
        }
        match self.cloud.chat_target() {
            // A cloud chat opens before its computer does, so its drafts go
            // by the account and the computer it is on.
            Some(target) => Some(Home {
                account: target.subject.clone(),
                workspace: crate::state::workspace_name(target.organization.as_deref()),
                computer: crate::computers::cloud_key(&target.workspace),
            }),
            None => home_of(&self.state, cx),
        }
    }

    /// The text of the draft in front. `None` while something else has the
    /// editor: that draft's text is in the store.
    fn live_draft_text(&self, cx: &App) -> Option<String> {
        if self.wizard.is_some() {
            return None;
        }
        if let Some(ComposerList::History { origin, .. }) = &self.list {
            return Some(origin.to_string());
        }
        let text = self.recall.unsent_draft();
        Some(text.map_or_else(|| self.input.read(cx).text().to_owned(), str::to_owned))
    }

    /// The composer shows another draft, or its workspace became known: read
    /// what the disk has for it.
    pub(super) fn sync_draft_disk(&mut self, cx: &mut Context<Self>) {
        if !cx.has_global::<DraftDisk>() {
            return;
        }
        if self.state.read(cx).workspace_content_revoked {
            // The account lost the workspace; so did its drafts.
            let lost = self.state.read(cx).workspace_name_open();
            for kept in self.profile_drafts.values().map(|bin| &bin.kept) {
                let Some(home) = &kept.home else { continue };
                if Some((home.account.as_str(), home.workspace.as_str()))
                    == lost
                        .as_ref()
                        .map(|(user, name)| (user.as_str(), name.as_str()))
                    && !cx.global::<DraftDisk>().forgot(kept)
                {
                    let folder = cx.global::<DraftDisk>().workspace(home);
                    forget(folder, cx);
                }
            }
            return;
        }
        if cx.global::<DraftDisk>().forgot(&self.kept) {
            // Signed out. What is in the editor is that account's until the
            // composer moves on; only the same account keeps it again.
            let account = |home: Option<&Home>| home.map(|home| home.account.clone());
            if account(self.draft_home(cx).as_ref()) != account(self.kept.home.as_ref()) {
                return;
            }
            self.kept = Kept::default();
        }
        if self.kept.home.is_none() {
            let Some(home) = self.draft_home(cx) else {
                return;
            };
            self.join_same_home(&home, cx);
            let disk = cx.global_mut::<DraftDisk>();
            disk.sequence += 1;
            disk.accounts.insert(home.account.clone());
            self.kept.opened = disk.sequence;
            self.kept.home = Some(home);
        }
        let key = self.current_key.clone();
        self.read_draft(key.clone(), cx);
        if self.kept.front.as_ref() != Some(&key) {
            self.kept.front = Some(key.clone());
            let settings = self
                .kept
                .places
                .get(&key)
                .and_then(|place| place.settings.clone());
            // The shell brings a cloud tab's own picks back.
            if key.is_empty()
                && let Some(settings) = settings
            {
                self.pickers.update(cx, |pickers, cx| {
                    pickers.restore_draft_settings(settings, cx)
                });
            }
        }
        self.draft_changed(cx);
    }

    /// One workspace can come up under a second profile scope (its engine was
    /// replaced). Its drafts are the same drafts: take them over as they are,
    /// followed by what was typed here meanwhile.
    fn join_same_home(&mut self, home: &Home, cx: &mut Context<Self>) {
        let disk = cx.global::<DraftDisk>();
        let Some(bin) = self
            .profile_drafts
            .values_mut()
            .find(|bin| bin.kept.home.as_ref() == Some(home) && !disk.forgot(&bin.kept))
        else {
            return;
        };
        let bin = super::ProfileDrafts {
            sending: bin.sending,
            cloud: std::mem::take(&mut bin.cloud),
            ..std::mem::take(bin)
        };
        let live = self.live_draft_text(cx).unwrap_or_default();
        let typed = self.drafts.carry_out(&self.current_key, live);
        self.drafts = bin.drafts;
        self.kept = bin.kept;
        self.cleared_drafts = bin.cleared_drafts;
        self.retired_cloud_canvas_keys = bin.retired_cloud_canvas_keys;
        self.known_cloud_canvas_keys = bin.known_cloud_canvas_keys;
        self.cloud_canvas_scope = bin.cloud_canvas_scope;
        // Its cloud tab closed with the switch; the draft is the canvas's.
        if let Some(from) = bin.cloud_canvas_key
            && is_canvas(&self.current_key)
            && self.drafts.held(&self.current_key, None).is_none()
        {
            let to = self.current_key.clone();
            self.drafts.rekey(&from, &to);
            self.kept.rekey(&from, &to);
        }
        if self.wizard.is_none() {
            let text = self.drafts.text(&self.current_key).to_owned();
            self.input.update(cx, |input, cx| input.set_text(text, cx));
        }
        let key = self.current_key.clone();
        self.place_restored_draft(&key, typed, cx);
    }

    /// The draft or its settings may have changed: save it once typing rests.
    pub(super) fn draft_changed(&mut self, cx: &mut Context<Self>) {
        if self.draft_save.is_some() || !cx.has_global::<DraftDisk>() {
            return;
        }
        self.draft_save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let _ = this.update(cx, |composer, cx| {
                composer.draft_save = None;
                composer.note_draft_settings(cx);
                composer.save_drafts(cx);
            });
        }));
    }

    /// Keep the picks made for the draft in front with it.
    pub(super) fn note_draft_settings(&mut self, cx: &App) {
        let key = &self.current_key;
        if self.kept.front.as_ref() == Some(key)
            && let Some(settings) = self.pickers.read(cx).draft_settings(cx)
            && let Some(place) = self.kept.places.get_mut(key)
            && place.reading.is_none()
        {
            place.settings = settings;
        }
    }

    fn draft_changes(&mut self, cx: &mut App) -> (Vec<Change>, Vec<String>) {
        let live = self.live_draft_text(cx);
        let live = live
            .as_deref()
            .map(|text| (self.current_key.as_str(), text));
        changes(
            &self.drafts,
            &mut self.kept,
            live,
            !self.side_chat,
            cx.global_mut::<DraftDisk>(),
        )
    }

    /// Bring the disk in step now, off the main thread.
    pub(super) fn save_drafts(&mut self, cx: &mut Context<Self>) {
        if !cx.has_global::<DraftDisk>() {
            return;
        }
        let (changes, unread) = self.draft_changes(cx);
        for key in unread {
            self.read_draft(key, cx);
        }
        self.run_changes(changes, cx).detach();
        if !self.kept.out.is_empty() {
            // Look again: the send may settle without another edit.
            self.draft_changed(cx);
        }
    }

    /// Whether all of `changes` were made.
    fn run_changes(&mut self, changes: Vec<Change>, cx: &mut Context<Self>) -> Task<bool> {
        if changes.is_empty() {
            return Task::ready(true);
        }
        let shared = cx.global::<DraftDisk>().shared.clone();
        let running = cx
            .background_executor()
            .spawn(async move { run_all(changes, &shared) });
        self.draft_saves += 1;
        cx.spawn(async move |this, cx| {
            let failed = running.await;
            let _ = this.update(cx, |composer, _| {
                composer.draft_saves -= 1;
                // The next change tries again.
                for place in composer.kept.places.values_mut() {
                    if place.folder.as_ref().is_some_and(|it| failed.contains(it)) {
                        place.saved = None;
                    }
                }
            });
            failed.is_empty()
        })
    }

    /// Save the drafts of `scope` now. Whether they are all on disk after it:
    /// what they say is then safe to forget elsewhere.
    pub(super) fn drafts_are_safe(&mut self, scope: &str, cx: &mut Context<Self>) -> Task<bool> {
        if !cx.has_global::<DraftDisk>() {
            return Task::ready(true);
        }
        let saving = self.draft_saves > 0;
        let live = self.live_draft_text(cx);
        let live = live
            .as_deref()
            .map(|text| (self.current_key.as_str(), text));
        let front = self.profile_scope == scope;
        let (drafts, kept, live) = if front {
            (&self.drafts, &mut self.kept, live)
        } else if let Some(bin) = self.profile_drafts.get_mut(scope) {
            (&bin.drafts, &mut bin.kept, None)
        } else {
            return Task::ready(false);
        };
        let known = kept.home.is_some();
        let disk = cx.global_mut::<DraftDisk>();
        let (changes, unread) = changes(drafts, kept, live, !self.side_chat, disk);
        let read = unread.is_empty() && kept.places.values().all(|place| place.reading.is_none());
        for key in unread.into_iter().filter(|_| front) {
            self.read_draft(key, cx);
        }
        let saved = self.run_changes(changes, cx);
        cx.spawn(async move |_, _| saved.await && known && read && !saving)
    }

    /// Whether `key`'s draft in front says what the disk has for it too.
    pub(super) fn draft_is_read(&self, key: &str, cx: &App) -> bool {
        !cx.has_global::<DraftDisk>()
            || self
                .kept
                .places
                .get(key)
                .is_some_and(|place| place.reading.is_none())
    }

    /// The draft of `key` just became `take`: so does its copy on disk, and
    /// what is written from now on gets another. Typed right before it was
    /// sent, it may not be there yet: write it now.
    pub(super) fn keep_taken(&mut self, key: &str, take: &mut DraftTake, cx: &mut Context<Self>) {
        let empty =
            take.text().trim().is_empty() && take.files().is_empty() && take.captures().is_empty();
        if empty || (is_canvas(key) && self.side_chat) || !cx.has_global::<DraftDisk>() {
            return;
        }
        let Some(home) = self.kept.home.clone() else {
            return;
        };
        let disk = cx.global_mut::<DraftDisk>();
        if disk.forgot(&self.kept) {
            return;
        }
        let place = self
            .kept
            .places
            .get_mut(key)
            .filter(|place| place.reading.is_none());
        let settings = place.as_ref().and_then(|place| place.settings.clone());
        let look = Look::of(
            &Held {
                text: take.text(),
                files: take.files(),
                captures: take.captures(),
            },
            settings.clone(),
        );
        let (folder, saved, joined) = match place {
            Some(place) => {
                let folder = place
                    .folder
                    .take()
                    .filter(|folder| !disk.out.contains_key(folder))
                    .unwrap_or_else(|| disk.folder(&home, key));
                let saved = place.saved.take();
                (folder, saved, std::mem::take(&mut place.joined))
            }
            // What the disk has for this chat isn't known yet.
            None if is_canvas(key) => (disk.folder(&home, key), None, Vec::new()),
            None => (disk.second_folder(&home, key), None, Vec::new()),
        };
        disk.sequence += 1;
        let kept = KeptTake {
            folder: folder.clone(),
            send: disk.sequence,
        };
        disk.claimed.insert(folder.clone());
        disk.out.insert(folder.clone(), kept.send);
        self.kept.out.push(Out {
            kept: kept.clone(),
            take: take.hold(),
            handing: false,
        });
        take.kept = Some(kept);
        if saved.as_ref() != Some(&look) {
            let files = take.files().iter().map(|file| {
                let name = self.drafts.original_name(&file.id);
                let name = name.map_or_else(|| file.name.clone(), ToString::to_string);
                (file.clone(), name)
            });
            let what = What::Write {
                home,
                chat: if is_canvas(key) {
                    String::new()
                } else {
                    key.to_owned()
                },
                text: take.text().to_owned(),
                files: files.collect(),
                captures: take.captures().to_vec(),
                settings,
                joined,
            };
            let change = cx.global_mut::<DraftDisk>().change(folder, what);
            self.run_changes(vec![change], cx).detach();
        }
        self.draft_changed(cx);
    }

    /// The message of `take` is about to be saved elsewhere. From here on it
    /// is no draft, even if this composer goes away.
    pub(super) fn handing_over(&mut self, take: &DraftTake) {
        let Some(kept) = &take.kept else { return };
        let bins = self.profile_drafts.values_mut().map(|bin| &mut bin.kept);
        for out in bins.chain([&mut self.kept]).flat_map(|kept| &mut kept.out) {
            if out.kept.send == kept.send {
                out.handing = true;
            }
        }
    }

    /// A failed send handed its draft back to a profile not in front.
    pub(super) fn save_profile_drafts(&mut self, scope: &str, cx: &mut Context<Self>) {
        if !cx.has_global::<DraftDisk>() {
            return;
        }
        let canvases = !self.side_chat;
        let Some(bin) = self.profile_drafts.get_mut(scope) else {
            return;
        };
        let (changes, _) = changes(
            &bin.drafts,
            &mut bin.kept,
            None,
            canvases,
            cx.global_mut::<DraftDisk>(),
        );
        self.run_changes(changes, cx).detach();
    }

    /// The app quits or this composer goes away: save on this thread, and let
    /// another composer open the new-chat drafts this one had.
    pub(super) fn flush_drafts(&mut self, leaving: bool, cx: &mut App) {
        if !cx.has_global::<DraftDisk>() {
            return;
        }
        self.note_draft_settings(cx);
        let (changes, _) = self.draft_changes(cx);
        let shared = cx.global::<DraftDisk>().shared.clone();
        run_all(changes, &shared);
        if leaving {
            let bins = self.profile_drafts.values().map(|bin| &bin.kept);
            let disk = cx.global_mut::<DraftDisk>();
            for kept in bins.chain([&self.kept]) {
                for folder in kept.places.values().filter_map(|it| it.folder.as_ref()) {
                    disk.claimed.remove(folder);
                }
                // Nothing sends these without their composer: whoever opens
                // the chat next finds them in the draft.
                for out in kept.out.iter().filter(|out| !out.handing) {
                    disk.release(&out.kept);
                }
            }
        }
    }

    /// The chat is deleted: so is its draft, read this run or not.
    pub(super) fn forget_draft(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(home) = self.kept.home.clone().filter(|_| !is_canvas(key)) else {
            return;
        };
        if cx.has_global::<DraftDisk>() {
            let folder = cx.global::<DraftDisk>().chat_folder(&home, key);
            let place = self.kept.places.entry(key.to_owned()).or_default();
            place.reading = None;
            place.joined = chat_folders(&folder);
            place.folder = None;
            self.draft_changed(cx);
        }
    }

    /// Read `key`'s draft from disk, once.
    fn read_draft(&mut self, key: String, cx: &mut Context<Self>) {
        let Some(home) = self.kept.home.clone() else {
            return;
        };
        if self.kept.places.contains_key(&key) || (is_canvas(&key) && self.side_chat) {
            return;
        }
        let disk = cx.global_mut::<DraftDisk>();
        disk.sequence += 1;
        let ticket = disk.sequence;
        let workspace = disk.workspace(&home);
        let chat = (!is_canvas(&key)).then(|| disk.chat_folder(&home, &key));
        let claimed = disk.claimed.clone();
        let out: HashSet<PathBuf> = disk.out.keys().cloned().collect();
        self.kept.places.insert(
            key,
            Place {
                reading: Some(ticket),
                ..Default::default()
            },
        );
        let reading = cx.background_executor().spawn(async move {
            match chat {
                Some(folder) => chat_drafts(&folder, &home, &out),
                None => newest_canvas(&workspace, &home, &claimed)
                    .into_iter()
                    .collect(),
            }
        });
        cx.spawn(async move |this, cx| {
            let found = reading.await;
            let _ = this.update(cx, |composer, cx| composer.draft_read(ticket, found, cx));
        })
        .detach();
    }

    fn draft_read(&mut self, ticket: u64, mut found: Vec<Found>, cx: &mut Context<Self>) {
        let of_ticket = |kept: &Kept| {
            kept.places
                .iter()
                .find(|(_, place)| place.reading == Some(ticket))
                .map(|(key, _)| key.clone())
        };
        let Some(key) = of_ticket(&self.kept) else {
            // Its profile left the front meanwhile: it is read when it returns.
            for bin in self.profile_drafts.values_mut() {
                if let Some(key) = of_ticket(&bin.kept) {
                    bin.kept.places.remove(&key);
                }
            }
            return;
        };
        // Sent meanwhile, or written since: not what was read.
        let disk = cx.global::<DraftDisk>();
        let since = lock(&disk.shared.done);
        found.retain(|draft| {
            !disk.out.contains_key(&draft.folder)
                && since
                    .get(&draft.folder)
                    .is_none_or(|done| done.newest() <= ticket)
        });
        drop(since);
        if !found.is_empty() && self.drafts.editor_borrowed() {
            self.kept.places.remove(&key);
            self.draft_changed(cx);
            return;
        }
        self.draft_changed(cx);
        let place = self.kept.places.entry(key.clone()).or_default();
        place.reading = None;
        if found.is_empty() {
            return;
        }
        let own = self
            .kept
            .home
            .as_ref()
            .filter(|_| !is_canvas(&key))
            .map(|home| cx.global::<DraftDisk>().chat_folder(home, &key));
        let mut folders: Vec<PathBuf> = found
            .iter_mut()
            .flat_map(|draft| {
                let copies = std::mem::take(&mut draft.copies);
                copies.into_iter().chain([draft.folder.clone()])
            })
            .collect();
        // It stays in the chat's own folder if that is one of them.
        let at = folders
            .iter()
            .position(|folder| Some(folder) == own.as_ref());
        let folder = folders.swap_remove(at.unwrap_or(folders.len() - 1));
        // Another composer may have opened the same new-chat draft first. A
        // chat's own draft has one place, whoever shows it.
        let claimed = cx.global_mut::<DraftDisk>().claimed.insert(folder.clone());
        if !claimed && is_canvas(&key) {
            return;
        }
        let settings = found.iter().rev().find_map(|draft| draft.settings.clone());
        let place = self.kept.places.entry(key.clone()).or_default();
        place.folder = Some(folder);
        place.joined = folders;
        place.settings = settings.clone();
        let mut missing = Vec::new();
        for draft in found {
            missing.extend(draft.missing);
            self.place_restored_draft(&key, draft.carried, cx);
        }
        if key == self.current_key
            && let Some(settings) = settings
        {
            self.pickers.update(cx, |pickers, cx| {
                pickers.restore_draft_settings(settings, cx)
            });
        }
        if !missing.is_empty() {
            self.failure = Some(
                format!(
                    "{} Attach it again or remove it to send.",
                    missing.join(" ")
                )
                .into(),
            );
            self.failure_key = Some(key);
        }
        cx.notify();
    }

    /// Put a draft read back on `key`, joining what was written there since.
    fn place_restored_draft(&mut self, key: &str, carried: CarriedDraft, cx: &mut Context<Self>) {
        if key == self.current_key && self.wizard.is_none() {
            let focus_pending = self.focus_pending;
            self.receive_carried_draft(carried, cx);
            self.focus_pending = focus_pending;
            return;
        }
        let mut text = self.drafts.text(key).to_owned();
        let restored = self.drafts.carry_in(key, carried, &text);
        if !text.is_empty() && !restored.is_empty() {
            text.push('\n');
        }
        text.push_str(&restored);
        self.drafts.save_text(key, text);
    }
}

#[cfg(test)]
#[path = "draft_disk/tests.rs"]
mod tests;
