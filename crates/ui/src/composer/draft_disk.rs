//! Unsent drafts on disk, so one survives a quit, a crash, a closed window
//! and a workspace switch.
//!
//! ```text
//! <data dir>/drafts/<account>/<workspace>/<chat>/draft.json    text, files, settings
//!                                               /<sha256>      a copy of a pasted file
//! ```
//!
//! A file attached from this computer is kept by path and content hash, never
//! copied; only bytes with no file behind them (a pasted image) are. Back
//! after a restart, a file that is gone or has changed stays on the draft as
//! missing and says why. Nothing here knows how a message is sent: a draft
//! taken for a send stays on disk until its [`DraftTake`] is dropped or settled.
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
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use gpui::{App, Context, Entity, Image};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::draft_store::{CarriedDraft, DraftStore, Held};
use super::{Composer, ComposerList};
use crate::appshots::{AccessibilitySnapshot, CapturedAppshot};
use crate::attachments::{
    AttachmentContent, MissingFile, MissingReason, StagedAttachment, format_by_extension,
};
use crate::pickers::DraftSettings;
use crate::state::AppState;

const DIRECTORY: &str = "drafts";
const FILE: &str = "draft.json";
const VERSION: u32 = 1;
const CANVAS: &str = "canvas-";
/// How long typing goes on before it is saved.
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
    /// Accounts whose drafts this run opened.
    accounts: HashSet<String>,
    sequence: u64,
}

impl gpui::Global for DraftDisk {}

#[derive(Default)]
struct Shared {
    /// The newest change each draft's folder saw: a save that runs late never
    /// undoes a newer one. Held while a change is made.
    done: Mutex<HashMap<PathBuf, u64>>,
    /// Accounts and workspaces that left, and when: what was saved for them
    /// before that is gone and stays gone.
    forgotten: Mutex<Vec<(PathBuf, u64)>>,
    /// Content hashes by file id and size: a file is hashed once, not on
    /// every pause in typing.
    hashes: Mutex<HashMap<(String, usize), String>>,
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
        accounts: HashSet::new(),
        sequence: 0,
    });
    cx.background_executor()
        .spawn(async move { sweep(&root, &shared, std::time::SystemTime::now()) })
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
        computer: if crate::computers::is_this_computer(state.entity_id(), cx) {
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
    let shared = disk.shared.clone();
    lock(&shared.forgotten).push((folder.clone(), sequence));
    cx.background_executor()
        .spawn(async move {
            let done = lock(&shared.done);
            for draft in draft_folders(&folder) {
                // Saved since: the account is back.
                if done.get(&draft).is_some_and(|done| *done > sequence) {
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
    /// The draft last in front, for bringing its settings back with it.
    front: Option<String>,
}

#[derive(Default)]
struct Place {
    /// Its folder, once it has one.
    folder: Option<PathBuf>,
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
    },
    Remove,
}

impl Change {
    fn run(self, shared: &Shared) -> std::io::Result<()> {
        let mut done = lock(&shared.done);
        if done
            .get(&self.folder)
            .is_some_and(|done| *done >= self.sequence)
        {
            return Ok(());
        }
        if shared.forgot(&self.folder, self.sequence) {
            return Ok(());
        }
        match self.what {
            What::Remove => remove(&self.folder)?,
            What::Write {
                home,
                chat,
                text,
                files,
                captures,
                settings,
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
                crate::computers::saved::write_private(&self.folder, FILE, &record)
                    .map_err(std::io::Error::other)?;
                // The record no longer names the copies of removed files.
                for entry in std::fs::read_dir(&self.folder)?.flatten() {
                    let name = entry.file_name();
                    if name != FILE && !copies.names.contains(&*name.to_string_lossy()) {
                        let _ = std::fs::remove_file(entry.path());
                    }
                }
            }
        }
        done.insert(self.folder, self.sequence);
        Ok(())
    }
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
            crate::computers::saved::write_private(self.folder, &record.sha256, file.bytes())
                .map_err(std::io::Error::other)?;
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

/// Drop drafts past their age and the oldest past the store's size.
fn sweep(root: &Path, shared: &Shared, now: std::time::SystemTime) {
    let mut drafts = Vec::new();
    for folder in draft_folders(root) {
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
                }
            }
            // Out for a send that may still hand it back.
            None if drafts.sending(&key) => continue,
            None => {
                place.saved = None;
                place.settings = None;
                What::Remove
            }
        };
        let folder = match what {
            What::Remove => place.folder.take(),
            What::Write { .. } => place.folder.clone(),
        };
        let Some(folder) = folder else { continue };
        if matches!(what, What::Remove) {
            disk.claimed.remove(&folder);
        }
        disk.sequence += 1;
        changes.push(Change {
            folder,
            sequence: disk.sequence,
            what,
        });
    }
    (changes, unread)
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

    /// A chat's folder follows from its key, so any later run finds it. A new
    /// chat has no lasting key: its folder is found by looking.
    fn folder(&self, home: &Home, key: &str) -> PathBuf {
        let name = if is_canvas(key) {
            format!("{CANVAS}{}", uuid::Uuid::new_v4())
        } else {
            hashed(&format!("{}\n{key}", home.computer))
        };
        self.workspace(home).join(name)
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
        self.run_changes(changes, cx);
        if self
            .kept
            .places
            .iter()
            .any(|(key, place)| place.folder.is_some() && self.drafts.sending(key))
        {
            // Look again: the send may settle without another edit.
            self.draft_changed(cx);
        }
    }

    fn run_changes(&mut self, changes: Vec<Change>, cx: &mut Context<Self>) {
        if changes.is_empty() {
            return;
        }
        let shared = cx.global::<DraftDisk>().shared.clone();
        let running = cx.background_executor().spawn(async move {
            changes
                .into_iter()
                .filter_map(|change| {
                    let folder = change.folder.clone();
                    let error = change.run(&shared).err()?;
                    tracing::warn!(%error, "a draft wasn't saved");
                    Some(folder)
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let failed = running.await;
            let _ = this.update(cx, |composer, _| {
                // The next change tries again.
                for place in composer.kept.places.values_mut() {
                    if place.folder.as_ref().is_some_and(|it| failed.contains(it)) {
                        place.saved = None;
                    }
                }
            });
        })
        .detach();
    }

    /// A message sent from `scope`'s drafts is saved: it comes back by itself
    /// after a restart, so its settled draft leaves the disk now, not at the
    /// next pause in typing. Until then a crash would bring back both.
    pub(super) fn sent_draft_is_safe(&mut self, scope: &str, cx: &mut Context<Self>) {
        if self.profile_scope == scope {
            self.save_drafts(cx);
        } else {
            self.save_profile_drafts(scope, cx);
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
        self.run_changes(changes, cx);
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
        for change in changes {
            if let Err(error) = change.run(&shared) {
                tracing::warn!(%error, "a draft wasn't saved");
            }
        }
        if leaving {
            let bins = self.profile_drafts.values().map(|bin| &bin.kept);
            let disk = cx.global_mut::<DraftDisk>();
            for place in bins
                .chain([&self.kept])
                .flat_map(|kept| kept.places.values())
            {
                if let Some(folder) = &place.folder {
                    disk.claimed.remove(folder);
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
            let folder = cx.global::<DraftDisk>().folder(&home, key);
            let place = self.kept.places.entry(key.to_owned()).or_default();
            place.reading = None;
            place.folder = Some(folder);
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
        let chat = (!is_canvas(&key)).then(|| disk.folder(&home, &key));
        let claimed = disk.claimed.clone();
        self.kept.places.insert(
            key,
            Place {
                reading: Some(ticket),
                ..Default::default()
            },
        );
        let reading = cx.background_executor().spawn(async move {
            match chat {
                Some(folder) => Some(restore(read_record(&folder, &home)?, folder)),
                None => newest_canvas(&workspace, &home, &claimed),
            }
        });
        cx.spawn(async move |this, cx| {
            let found = reading.await;
            let _ = this.update(cx, |composer, cx| composer.draft_read(ticket, found, cx));
        })
        .detach();
    }

    fn draft_read(&mut self, ticket: u64, found: Option<Found>, cx: &mut Context<Self>) {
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
        if found.is_some() && self.drafts.editor_borrowed() {
            self.kept.places.remove(&key);
            self.draft_changed(cx);
            return;
        }
        self.draft_changed(cx);
        let place = self.kept.places.entry(key.clone()).or_default();
        place.reading = None;
        let Some(found) = found else { return };
        // Another composer may have opened the same new-chat draft first. A
        // chat's own draft has one place, whoever shows it.
        let claimed = cx
            .global_mut::<DraftDisk>()
            .claimed
            .insert(found.folder.clone());
        if !claimed && is_canvas(&key) {
            return;
        }
        place.folder = Some(found.folder);
        place.settings = found.settings.clone();
        self.place_restored_draft(&key, found.carried, cx);
        if key == self.current_key
            && let Some(settings) = found.settings
        {
            self.pickers.update(cx, |pickers, cx| {
                pickers.restore_draft_settings(settings, cx)
            });
        }
        if !found.missing.is_empty() {
            self.failure = Some(
                format!(
                    "{} Attach it again or remove it to send.",
                    found.missing.join(" ")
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
