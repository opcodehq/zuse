//! Working-tree snapshots for the "Latest turn" scope, kept out of the
//! checkout's object database.
//!
//! A snapshot is `git add -A` into a throwaway index followed by `git
//! write-tree`, and `git add` writes a blob for every file it hashes. Those
//! blobs used to land in the checkout's own `.git/objects`, where nothing ever
//! referenced them. A checkout with an unignored build directory collected
//! ~20 GB of loose objects that way, and git's auto-maintenance (run after
//! every commit, merge and fetch) then tried to delta-compress them: one
//! multi-gigabyte `pack-objects` per agent commit, 23 at once on the machine
//! that reported it.
//!
//! Two rules keep that from happening again:
//!
//! - **Zuse's objects stay in Zuse's directory.** Each snapshot writes into
//!   its own object directory under the data dir (`GIT_OBJECT_DIRECTORY`) and
//!   reads the checkout's objects as an alternate. The checkout's database is
//!   never written to. Temporary stores retire with their readers; a single
//!   durable latest base per chat survives restart in a pack of what the
//!   checkout's commit does not hold, and a private ref keeps that commit.
//! - **The work is bounded.** Untracked files past [`MAX_UNTRACKED_FILE_BYTES`]
//!   and untracked directories past the untracked budget are left out, and the
//!   whole snapshot runs under [`SNAPSHOT_TIMEOUT`]. A left-out path simply
//!   never shows in the turn diff; tracked files are always snapshotted.
//!
//! Git still refreshes the mtime of checkout objects a snapshot finds there
//! instead of writing them (as it did before), so pruning the checkout while
//! a turn is open can make that turn's diff unreadable until the next turn.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

mod message_files;
mod persistence;
mod put_back;
mod upkeep;
pub(crate) use message_files::DIR as MESSAGE_FILES_DIR;
pub(super) use persistence::{forget as forget_saved, load as load_saved, sweep_saved};
pub(crate) use put_back::FilesSince;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

use super::{MAX_PATH_ARGUMENT_BYTES, capture_git, path_argument, path_batches};
use crate::EngineError;
use crate::repos::Repos;

/// Snapshot stores live in `{data_dir}/turn-snapshots/{run}/{snapshot}`.
const STORE_DIR: &str = "turn-snapshots";
/// Largest untracked file a snapshot carries. The Changes pane cannot render
/// more than [`super::MAX_DIFF_SOURCE_BYTES`] of a file anyway; the headroom
/// keeps ordinary binary assets (screenshots, fonts) in the file list.
const MAX_UNTRACKED_FILE_BYTES: u64 = 8 * 1024 * 1024;
/// Budget for untracked content, applied to each untracked directory on its
/// own and then to everything that is left. Source-sized trees fit with room
/// to spare; build output, dependency trees and datasets do not.
const MAX_UNTRACKED_FILES: usize = 10_000;
const MAX_UNTRACKED_BYTES: u64 = 256 * 1024 * 1024;
/// Cap on one untracked listing from git.
const MAX_UNTRACKED_LISTING_BYTES: usize = 8 * 1024 * 1024;
/// Backstop for a whole snapshot (a wedged mount, a hung clean filter). The
/// budgets above keep a healthy checkout far below it.
const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(120);

#[cfg(windows)]
const ALTERNATES_SEPARATOR: char = ';';
#[cfg(not(windows))]
const ALTERNATES_SEPARATOR: char = ':';

/// A working tree written as a git tree, together with the private object
/// store that holds it. Temporary stores retire with their last reader;
/// the latest persisted store stays until replaced by another turn.
#[derive(Debug, Clone)]
pub struct TreeSnapshot {
    tree: String,
    store: Arc<ObjectStore>,
    /// Untracked paths left out of `tree` (git's spelling, from the root).
    /// A snapshot layered on this one leaves them as they are here.
    skipped: Arc<Vec<Vec<u8>>>,
}

impl TreeSnapshot {
    /// `git write-tree` sha of the tracked + untracked (unignored) tree.
    pub fn tree(&self) -> &str {
        &self.tree
    }

    /// Point a git command at this snapshot's objects. Without it the tree
    /// does not exist as far as the checkout is concerned.
    pub(super) fn apply_to(&self, cmd: &mut tokio::process::Command) {
        self.store.apply_to(cmd);
    }

    pub(in crate::diff_sync) fn is_persistent(&self) -> bool {
        self.store.persistent.load(Ordering::Acquire)
    }

    pub(in crate::diff_sync) fn has_skipped(&self) -> bool {
        !self.skipped.is_empty()
    }
}

/// One snapshot's object directory.
#[derive(Debug)]
struct ObjectStore {
    dir: PathBuf,
    /// `GIT_ALTERNATE_OBJECT_DIRECTORIES`: the checkout's objects, behind the
    /// base snapshot's when there is one.
    alternates: OsString,
    /// A layered snapshot reads through its base's directory, so the base
    /// has to outlive it.
    _base: Option<Arc<ObjectStore>>,
    persistent: AtomicBool,
}

impl ObjectStore {
    async fn create(
        repos: &Repos,
        root: &Path,
        base: Option<&Arc<ObjectStore>>,
    ) -> Result<Self, EngineError> {
        let alternates = match base {
            Some(base) => {
                let mut value = alternates_value(&[&base.objects_dir()]);
                value.push(ALTERNATES_SEPARATOR.to_string());
                value.push(&base.alternates);
                value
            }
            None => {
                // `--git-path` resolves linked worktrees to the shared database.
                let listed = capture_git(
                    root,
                    &[
                        "rev-parse",
                        "--path-format=absolute",
                        "--git-path",
                        "objects",
                    ],
                    16 * 1024,
                )
                .await?;
                let mut path = listed.stdout.as_slice();
                while let Some(rest) = path
                    .strip_suffix(b"\n")
                    .or_else(|| path.strip_suffix(b"\r"))
                {
                    path = rest;
                }
                if path.is_empty() {
                    return Err(EngineError::Other("git object directory unknown".into()));
                }
                Self::alternates_for_objects_dir(Path::new(&path_argument(path)))
            }
        };
        Self::create_with_alternates(repos, alternates, base).await
    }

    fn alternates_for_objects_dir(objects_dir: &Path) -> OsString {
        let mut value = alternates_value(&[objects_dir]);
        // A checkout that already borrows objects this way keeps doing so.
        if let Some(inherited) = std::env::var_os("GIT_ALTERNATE_OBJECT_DIRECTORIES")
            .filter(|inherited| !inherited.is_empty())
        {
            value.push(ALTERNATES_SEPARATOR.to_string());
            value.push(inherited);
        }
        value
    }

    async fn create_with_alternates(
        repos: &Repos,
        alternates: OsString,
        base: Option<&Arc<ObjectStore>>,
    ) -> Result<Self, EngineError> {
        // Absolute: git resolves `GIT_OBJECT_DIRECTORY` against the checkout
        // (`-C`), not against this process's directory.
        let dir = std::path::absolute(store_root(repos.data_dir()))
            .map_err(|error| EngineError::Other(format!("turn snapshot store: {error}")))?
            .join(uuid::Uuid::new_v4().to_string());
        let objects = dir.join("objects");
        tokio::fs::create_dir_all(&objects)
            .await
            .map_err(|error| EngineError::Other(format!("turn snapshot store: {error}")))?;
        Ok(Self {
            dir,
            alternates,
            _base: base.cloned(),
            persistent: AtomicBool::new(false),
        })
    }

    fn objects_dir(&self) -> PathBuf {
        self.dir.join("objects")
    }

    fn apply_to(&self, cmd: &mut tokio::process::Command) {
        cmd.env("GIT_OBJECT_DIRECTORY", self.objects_dir());
        cmd.env("GIT_ALTERNATE_OBJECT_DIRECTORIES", &self.alternates);
    }
}

impl Drop for ObjectStore {
    fn drop(&mut self) {
        if self.persistent.load(Ordering::Acquire) {
            return;
        }
        let dir = std::mem::take(&mut self.dir);
        // A store can hold thousands of loose objects: delete it off the
        // runtime's worker threads.
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                runtime.spawn_blocking(move || {
                    persistence::remove_store(&dir);
                });
            }
            Err(_) => persistence::remove_store(&dir),
        }
    }
}

/// Encode directories for `GIT_ALTERNATE_OBJECT_DIRECTORIES`. Git splits the
/// value on the platform's path-list separator, and reads an entry that
/// starts with `"` as a C-quoted path, which is the only way to name a
/// directory containing that separator.
fn alternates_value(dirs: &[&Path]) -> OsString {
    let mut value = OsString::new();
    for (index, dir) in dirs.iter().enumerate() {
        if index > 0 {
            value.push(ALTERNATES_SEPARATOR.to_string());
        }
        match dir.to_str() {
            Some(text) if text.contains(ALTERNATES_SEPARATOR) || text.starts_with('"') => {
                value.push("\"");
                value.push(text.replace('\\', "\\\\").replace('"', "\\\""));
                value.push("\"");
            }
            _ => value.push(dir.as_os_str()),
        }
    }
    value
}

/// This process's stores. An engine holds its data dir exclusively
/// ([`crate::InstanceLock`]), so any sibling directory was left by a run that
/// is gone — see [`sweep_stale_stores`].
fn store_root(data_dir: &Path) -> PathBuf {
    data_dir.join(STORE_DIR).join(run_id())
}

fn run_id() -> &'static str {
    static RUN_ID: OnceLock<String> = OnceLock::new();
    RUN_ID.get_or_init(|| {
        format!(
            "{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_micros()
        )
    })
}

/// Delete temporary stores of earlier engine runs. Durable saved bases live
/// under a separate directory and remain reachable through their metadata.
/// Requires a tokio runtime.
pub(super) fn sweep_stale_stores(data_dir: &Path) {
    let parent = data_dir.join(STORE_DIR);
    tokio::task::spawn_blocking(move || remove_other_runs(&parent, OsStr::new(run_id())));
}

fn remove_other_runs(parent: &Path, current: &OsStr) {
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name() == current || entry.file_name() == OsStr::new("saved") {
            continue;
        }
        let path = entry.path();
        if std::fs::remove_dir_all(&path).is_err() {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// Write the checkout's current tracked + untracked (unignored) tree into a
/// private object store: `git add -A` under a throwaway `GIT_INDEX_FILE`, then
/// `git write-tree`. Neither the real index nor the checkout's object database
/// is touched. Costs one hash pass over the tracked files and the untracked
/// files within budget (no stat cache in a fresh index).
pub async fn snapshot_tree(repos: &Repos, root: &Path) -> Result<TreeSnapshot, EngineError> {
    snapshot_tree_onto(repos, root, None).await
}

/// [`snapshot_tree`] layered on `base`: objects the base already holds are
/// read from its store instead of being written again, so the new store only
/// carries what changed since. The result keeps `base` alive.
pub(super) async fn snapshot_tree_onto(
    repos: &Repos,
    root: &Path,
    base: Option<&TreeSnapshot>,
) -> Result<TreeSnapshot, EngineError> {
    // The git children are `kill_on_drop`: timing out takes them down too.
    // Boxed because the future embeds several 64 KiB git read buffers, which
    // callers would otherwise carry inline in their own frames.
    let snapshot = Box::pin(write_snapshot(repos, root, base));
    match tokio::time::timeout(SNAPSHOT_TIMEOUT, snapshot).await {
        Ok(result) => result,
        Err(_) => Err(EngineError::Other(format!(
            "turn snapshot timed out after {}s",
            SNAPSHOT_TIMEOUT.as_secs()
        ))),
    }
}

async fn try_clean_head_tree_snapshot(repos: &Repos, root: &Path) -> Option<TreeSnapshot> {
    let (status, rev) = tokio::join!(
        capture_git(
            root,
            &["status", "--porcelain=v1", "-z", "--untracked-files=normal"],
            4 * 1024,
        ),
        capture_git(
            root,
            &[
                "rev-parse",
                "--verify",
                "HEAD^{tree}",
                "--path-format=absolute",
                "--git-path",
                "objects",
            ],
            16 * 1024,
        ),
    );
    let status = status.ok()?;
    if !status.stdout.is_empty() {
        return None;
    }
    let rev = rev.ok()?;
    let mut lines = rev.stdout.split(|&b| b == b'\n').filter(|l| !l.is_empty());
    let tree_bytes = lines.next()?;
    let objects_bytes = lines.next()?;
    if lines.next().is_some() {
        return None;
    }
    let tree = std::str::from_utf8(tree_bytes.strip_suffix(b"\r").unwrap_or(tree_bytes))
        .ok()?
        .to_owned();
    if !matches!(tree.len(), 40 | 64) || !tree.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let objects_bytes = objects_bytes.strip_suffix(b"\r").unwrap_or(objects_bytes);
    if objects_bytes.is_empty() {
        return None;
    }
    let alternates =
        ObjectStore::alternates_for_objects_dir(Path::new(&path_argument(objects_bytes)));
    let store = Arc::new(
        ObjectStore::create_with_alternates(repos, alternates, None)
            .await
            .ok()?,
    );
    Some(TreeSnapshot {
        tree,
        store,
        skipped: Arc::new(Vec::new()),
    })
}

async fn write_snapshot(
    repos: &Repos,
    root: &Path,
    base: Option<&TreeSnapshot>,
) -> Result<TreeSnapshot, EngineError> {
    // A custom profile inside a project must never snapshot its own databases
    // or packs recursively, even if the user has not ignored that directory.
    tokio::fs::create_dir_all(repos.data_dir()).await?;
    let canonical_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let profile = std::fs::canonicalize(repos.data_dir())?;
    let profile_relative = profile.strip_prefix(&canonical_root).ok();
    if let Some(relative) = profile_relative {
        if relative.as_os_str().is_empty() {
            return Err(EngineError::Other(
                "The engine profile cannot also be the turn-review checkout root.".into(),
            ));
        }
    } else if base.is_none()
        && let Some(clean) = try_clean_head_tree_snapshot(repos, root).await
    {
        return Ok(clean);
    }

    let store = Arc::new(ObjectStore::create(repos, root, base.map(|base| &base.store)).await?);
    let mut skipped = untracked_to_skip(root).await?;
    if let Some(relative) = profile_relative {
        let path = relative.as_os_str().as_encoded_bytes().to_vec();
        if !skipped.contains(&path) {
            skipped.push(path);
        }
    }

    let index = store.dir.join("index");
    if let Some(base) = base {
        // Start from the base tree and leave out what either side left out:
        // a path skipped on one side only (a directory that crossed the
        // budget mid-turn) then keeps its base state instead of showing as
        // thousands of added or deleted files.
        let read = snapshot_git(
            root,
            &store,
            Some(&index),
            &["read-tree", base.tree()],
            None,
        )
        .await
        .map_err(|e| EngineError::Other(format!("git read-tree failed: {e}")))?;
        if !read.status.success() {
            return Err(EngineError::Other(format!(
                "git read-tree: {}",
                String::from_utf8_lossy(&read.stderr).trim()
            )));
        }
        let known: std::collections::HashSet<&[u8]> = skipped.iter().map(Vec::as_slice).collect();
        let inherited: Vec<Vec<u8>> = base
            .skipped
            .iter()
            .filter(|path| !known.contains(path.as_slice()))
            .cloned()
            .collect();
        skipped.extend(inherited);
    }
    // NUL-separated pathspecs on stdin: no argv limit, no quoting.
    let mut pathspecs = b".\0".to_vec();
    for path in &skipped {
        pathspecs.extend_from_slice(b":(top,exclude,literal)");
        pathspecs.extend_from_slice(path);
        pathspecs.push(0);
    }
    let added = snapshot_git(
        root,
        &store,
        Some(&index),
        &[
            "add",
            "-A",
            "--ignore-errors",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ],
        Some(pathspecs),
    )
    .await
    .map_err(|e| EngineError::Other(format!("git add failed: {e}")))?;
    if !added.status.success() {
        return Err(EngineError::Other(format!(
            "git add: {}",
            String::from_utf8_lossy(&added.stderr).trim()
        )));
    }
    let written = snapshot_git(root, &store, Some(&index), &["write-tree"], None)
        .await
        .map_err(|e| EngineError::Other(format!("git write-tree failed: {e}")));
    // The tree is all that is kept; the index can run to tens of megabytes.
    let _ = tokio::fs::remove_file(&index).await;
    let written = written?;
    if !written.status.success() {
        return Err(EngineError::Other(format!(
            "git write-tree: {}",
            String::from_utf8_lossy(&written.stderr).trim()
        )));
    }
    Ok(TreeSnapshot {
        tree: String::from_utf8_lossy(&written.stdout).trim().to_string(),
        store,
        skipped: Arc::new(skipped),
    })
}

async fn snapshot_git(
    root: &Path,
    store: &ObjectStore,
    index: Option<&Path>,
    args: &[&str],
    stdin: Option<Vec<u8>>,
) -> std::io::Result<std::process::Output> {
    let mut cmd = tokio::process::Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.as_std_mut().creation_flags(0x08000000);
    }
    cmd.arg("-C").arg(root).args(args);
    if let Some(index) = index {
        cmd.env("GIT_INDEX_FILE", index);
    }
    store.apply_to(&mut cmd);
    cmd.stdin(if stdin.is_some() {
        std::process::Stdio::piped()
    } else {
        std::process::Stdio::null()
    });
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());
    cmd.kill_on_drop(true);
    let mut child = cmd.spawn()?;
    if let Some(input) = stdin
        && let Some(mut pipe) = child.stdin.take()
    {
        // A short pathspec list would drop exclusions, so a failed write is
        // an error rather than something to carry on from.
        pipe.write_all(&input).await?;
        pipe.shutdown().await?;
    }
    child.wait_with_output().await
}

/// The untracked paths `git add` must leave out, as git spells them relative
/// to the checkout root.
///
/// Git lists untracked content as units: a file, or a wholly untracked
/// directory. A directory over the untracked budget goes as one unit (a build
/// tree is useless in part); inside the directories that fit, and among loose
/// files, only files past [`MAX_UNTRACKED_FILE_BYTES`] go. If what remains
/// still exceeds the budget, every untracked unit goes and the snapshot covers
/// tracked files only.
async fn untracked_to_skip(root: &Path) -> Result<Vec<Vec<u8>>, EngineError> {
    let listing = capture_git(
        root,
        &[
            "ls-files",
            "--others",
            "--exclude-standard",
            "--directory",
            "-z",
        ],
        MAX_UNTRACKED_LISTING_BYTES,
    )
    .await?;
    if listing.truncated {
        return Err(EngineError::Other(
            "too many untracked paths to snapshot".into(),
        ));
    }
    let units = split_nul(&listing.stdout);
    if units.is_empty() {
        return Ok(Vec::new());
    }

    // Budget-check directories with a walk that stops at the budget, before
    // asking git to enumerate them: git lists a directory in full or not at
    // all, which takes seconds on a build tree. The walk runs on a blocking
    // thread, which outlives this future if the snapshot times out, so the
    // guard tells it to stop.
    let cancel = CancellationToken::new();
    let _stop_walk = cancel.clone().drop_guard();
    let walk_root = root.to_path_buf();
    let walk_units = units.clone();
    let (mut skipped, dirs, files) =
        tokio::task::spawn_blocking(move || triage_units(&walk_root, walk_units, &cancel))
            .await
            .map_err(|error| EngineError::Other(format!("untracked walk: {error}")))?;

    // Files inside the directories that fit, in git's own spelling: only git
    // knows which of them are ignored, and the names go back to git as
    // pathspecs. Loose files are units of their own.
    let mut measured: Vec<Unit> = files
        .into_iter()
        .map(|path| Unit {
            files: vec![path.clone()],
            path,
        })
        .collect();
    let dir_units: std::collections::HashMap<Vec<u8>, usize> = dirs
        .iter()
        .enumerate()
        .map(|(index, dir)| (dir.clone(), measured.len() + index))
        .collect();
    measured.extend(dirs.iter().map(|dir| Unit {
        path: dir.clone(),
        files: Vec::new(),
    }));
    for batch in path_batches(&dirs, MAX_PATH_ARGUMENT_BYTES) {
        let mut args: Vec<OsString> = [
            "--literal-pathspecs",
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
        ]
        .into_iter()
        .map(OsString::from)
        .collect();
        args.extend(batch.iter().map(|dir| path_argument(dir)));
        let listed = capture_git(root, &args, MAX_UNTRACKED_LISTING_BYTES).await?;
        if listed.truncated {
            // Unmeasurable: leave every directory out, keep the loose files.
            skipped.extend(dirs);
            return Ok(skipped);
        }
        for file in split_nul(&listed.stdout) {
            // Git's untracked units never nest: the file belongs to the one
            // listed directory among its ancestors.
            let owner = file
                .iter()
                .enumerate()
                .filter(|(_, byte)| **byte == b'/')
                .find_map(|(end, _)| dir_units.get(&file[..=end]));
            if let Some(&owner) = owner {
                measured[owner].files.push(file);
            }
        }
    }

    let stat_root = root.to_path_buf();
    let (oversized, excess) = tokio::task::spawn_blocking(move || fit_units(&stat_root, measured))
        .await
        .map_err(|error| EngineError::Other(format!("untracked stat: {error}")))?;
    skipped.extend(oversized);
    skipped.extend(excess);
    Ok(skipped)
}

/// An untracked unit (a loose file, or a wholly untracked directory) and the
/// files it holds, as git spells them.
struct Unit {
    path: Vec<u8>,
    files: Vec<Vec<u8>>,
}

fn split_nul(bytes: &[u8]) -> Vec<Vec<u8>> {
    bytes
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(<[u8]>::to_vec)
        .collect()
}

/// Sort untracked units into directories over budget (skipped whole),
/// directories that fit, and loose files. Git marks a directory with a
/// trailing slash.
#[allow(clippy::type_complexity)]
fn triage_units(
    root: &Path,
    units: Vec<Vec<u8>>,
    cancel: &CancellationToken,
) -> (Vec<Vec<u8>>, Vec<Vec<u8>>, Vec<Vec<u8>>) {
    let mut skipped = Vec::new();
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for unit in units {
        if cancel.is_cancelled() {
            break;
        }
        if !unit.ends_with(b"/") {
            files.push(unit);
        } else if dir_exceeds_budget(&root.join(path_argument(&unit))) {
            skipped.push(unit);
        } else {
            dirs.push(unit);
        }
    }
    (skipped, dirs, files)
}

/// True once `dir` holds more unignored content than the untracked budget.
/// Stops at the budget, so the cost is bounded however large the directory
/// is. Files past the per-file cap count as files but not as bytes: they are
/// left out one by one, and must not condemn the directory around them.
fn dir_exceeds_budget(dir: &Path) -> bool {
    let mut files = 0usize;
    let mut bytes = 0u64;
    let walk = ignore::WalkBuilder::new(dir)
        .hidden(false)
        .ignore(false)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .filter_entry(|entry| entry.file_name() != ".git")
        .build();
    for entry in walk.flatten() {
        let Some(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            continue;
        }
        files += 1;
        if kind.is_file()
            && let Ok(metadata) = entry.metadata()
            && metadata.len() <= MAX_UNTRACKED_FILE_BYTES
        {
            bytes += metadata.len();
        }
        if files > MAX_UNTRACKED_FILES || bytes > MAX_UNTRACKED_BYTES {
            return true;
        }
    }
    false
}

/// Files past the per-file cap, then the units to leave out so the rest fits
/// the untracked budget: the largest go first, so one big directory or a
/// pile of assets costs only itself and new source files keep showing. A
/// path that vanished since git listed it costs nothing; `git add
/// --ignore-errors` copes with it.
fn fit_units(root: &Path, units: Vec<Unit>) -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
    let mut oversized = Vec::new();
    // (path, files, bytes) of what each unit would add.
    let mut costs = Vec::with_capacity(units.len());
    for unit in units {
        let (mut files, mut bytes) = (0usize, 0u64);
        for file in unit.files {
            let Ok(metadata) = std::fs::symlink_metadata(root.join(path_argument(&file))) else {
                continue;
            };
            if metadata.is_file() && metadata.len() > MAX_UNTRACKED_FILE_BYTES {
                oversized.push(file);
                continue;
            }
            files += 1;
            if metadata.is_file() {
                bytes += metadata.len();
            }
        }
        costs.push((unit.path, files, bytes));
    }
    let mut files: usize = costs.iter().map(|(_, files, _)| files).sum();
    let mut bytes: u64 = costs.iter().map(|(_, _, bytes)| bytes).sum();
    let mut excess = Vec::new();
    if files <= MAX_UNTRACKED_FILES && bytes <= MAX_UNTRACKED_BYTES {
        return (oversized, excess);
    }
    // Largest first, measured against the budget it overruns most.
    let weight = |unit_files: usize, unit_bytes: u64| {
        (unit_files as f64 / MAX_UNTRACKED_FILES as f64)
            .max(unit_bytes as f64 / MAX_UNTRACKED_BYTES as f64)
    };
    costs.sort_by(|a, b| weight(b.1, b.2).total_cmp(&weight(a.1, a.2)));
    for (path, unit_files, unit_bytes) in costs {
        if files <= MAX_UNTRACKED_FILES && bytes <= MAX_UNTRACKED_BYTES {
            break;
        }
        files -= unit_files;
        bytes -= unit_bytes;
        // A loose file's oversized self is already left out.
        if unit_files > 0 || unit_bytes > 0 {
            excess.push(path);
        }
    }
    (oversized, excess)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};

    use super::TreeSnapshot;
    use crate::repos::Repos;

    pub(super) async fn git(cwd: &Path, args: &[&str]) {
        let output = tokio::process::Command::new("git")
            .args(args)
            .current_dir(cwd)
            .env("GIT_AUTHOR_NAME", "test")
            .env("GIT_AUTHOR_EMAIL", "test@test")
            .env("GIT_COMMITTER_NAME", "test")
            .env("GIT_COMMITTER_EMAIL", "test@test")
            .output()
            .await
            .expect("git spawns");
        assert!(
            output.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// A repo with one committed file `a.txt`, and a `Repos` whose data dir
    /// sits next to it.
    pub(super) async fn fixture(tmp: &Path) -> (PathBuf, Repos, PathBuf) {
        let root = tmp.join("repo");
        std::fs::create_dir_all(&root).expect("repo dir");
        git(&root, &["init", "-b", "main"]).await;
        std::fs::write(root.join("a.txt"), "one\ntwo\n").expect("write a.txt");
        git(&root, &["add", "."]).await;
        git(&root, &["commit", "-m", "initial"]).await;
        let data_dir = tmp.join("data");
        let repos =
            Repos::with_worktrees_root(&data_dir, "device-test", data_dir.join("worktrees"));
        (root, repos, data_dir)
    }

    /// Git writes the index only under `index.lock`. The snapshot at a turn's
    /// start took it and made a cloud computer's `git switch` fail, and its
    /// setup with it.
    #[tokio::test]
    async fn a_turn_snapshot_never_takes_the_checkouts_index_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let (root, repos, _) = fixture(tmp.path()).await;
        let index = root.join(".git/index");
        let before = std::fs::read(&index).unwrap();
        // The same content with another time: `status` would store that the
        // file is unchanged.
        let file = std::fs::File::options()
            .write(true)
            .open(root.join("a.txt"))
            .unwrap();
        let past = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        file.set_modified(past).unwrap();
        super::snapshot_tree(&repos, &root).await.unwrap();
        assert!(
            std::fs::read(&index).unwrap() == before,
            "the turn snapshot wrote the index"
        );
    }

    /// Every file under the checkout's object database, relative to it.
    pub(super) fn checkout_objects(root: &Path) -> BTreeSet<PathBuf> {
        fn collect(dir: &Path, base: &Path, out: &mut BTreeSet<PathBuf>) {
            for entry in std::fs::read_dir(dir).expect("read objects dir").flatten() {
                let path = entry.path();
                if path.is_dir() {
                    collect(&path, base, out);
                } else {
                    let relative = path.strip_prefix(base).expect("under base");
                    // Git's detached auto-maintenance may briefly hold this
                    // lock after the fixture commit. It is not a stored object.
                    if relative != Path::new("maintenance.lock") {
                        out.insert(relative.to_path_buf());
                    }
                }
            }
        }
        let objects = root.join(".git").join("objects");
        let mut out = BTreeSet::new();
        collect(&objects, &objects, &mut out);
        out
    }

    /// Paths in the snapshot's tree, read through the snapshot's own store.
    pub(super) async fn tree_paths(root: &Path, snapshot: &TreeSnapshot) -> BTreeSet<String> {
        let mut cmd = tokio::process::Command::new("git");
        cmd.arg("-C")
            .arg(root)
            .args(["ls-tree", "-r", "--name-only", "-z", snapshot.tree()]);
        snapshot.apply_to(&mut cmd);
        let output = cmd.output().await.expect("git ls-tree spawns");
        assert!(
            output.status.success(),
            "ls-tree failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output
            .stdout
            .split(|byte| *byte == 0)
            .filter(|path| !path.is_empty())
            .map(|path| String::from_utf8_lossy(path).into_owned())
            .collect()
    }
}

#[cfg(test)]
mod persistence_tests {
    use super::tests::{checkout_objects, fixture, git, tree_paths};
    use super::*;
    #[tokio::test]
    async fn durable_base_survives_drop_sweep_and_checkout_pruning_without_writing_project_objects()
    {
        let temp = tempfile::tempdir().unwrap();
        let (root, _, _) = fixture(temp.path()).await;
        let data = root.join("private-profile");
        let repos = Repos::new(&data, "device-test");
        std::fs::write(root.join("unchanged.txt"), "committed before snapshot\n").unwrap();
        git(&root, &["add", "."]).await;
        git(&root, &["commit", "-m", "Unchanged content"]).await;
        std::fs::write(root.join("a.txt"), "user edit before turn\n").unwrap();
        std::fs::write(root.join("pre.txt"), "already untracked\n").unwrap();
        let before = checkout_objects(&root);
        let at = chrono::Utc::now();
        let saved = snapshot_tree(&repos, &root)
            .await
            .unwrap()
            .persist_latest(&data, "chat/a", &root, at)
            .await
            .unwrap();
        assert_eq!(
            checkout_objects(&root),
            before,
            "turn persistence must not pollute the project database"
        );
        let objects = saved.store.dir.clone();
        drop(saved);
        // The pack leaves out what the commit holds, so the commit has to stay
        // even when nothing of the project's own reaches it any more.
        git(&root, &["reset", "-q", "--hard", "HEAD~1"]).await;
        git(&root, &["reflog", "expire", "--expire=now", "--all"]).await;
        git(&root, &["gc", "--prune=now"]).await;
        remove_other_runs(&data.join(STORE_DIR), OsStr::new(run_id()));
        persistence::sweep_saved(&data);
        let loaded = load_saved(&data, "chat/a").unwrap().unwrap();
        assert_eq!(loaded.at, at);
        assert!(objects.exists());
        assert!(tree_paths(&root, &loaded.tree).await.contains("pre.txt"));
        assert!(
            tree_paths(&root, &loaded.tree)
                .await
                .iter()
                .all(|p| !p.starts_with("private-profile/"))
        );
        let source = crate::diff_sync::capture_git_in(
            &root,
            &["show", &format!("{}:a.txt", loaded.tree.tree())],
            1024,
            Some(&loaded.tree),
        )
        .await
        .unwrap();
        assert_eq!(source.stdout, b"user edit before turn\n");
        let unchanged = crate::diff_sync::capture_git_in(
            &root,
            &["show", &format!("{}:unchanged.txt", loaded.tree.tree())],
            1024,
            Some(&loaded.tree),
        )
        .await
        .unwrap();
        assert_eq!(unchanged.stdout, b"committed before snapshot\n");
        assert!(load_saved(&data, "another-chat").unwrap().is_none());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let metadata = std::fs::read_dir(data.join(STORE_DIR).join("saved"))
                .unwrap()
                .flatten()
                .find(|e| e.path().extension().is_some_and(|x| x == "json"))
                .unwrap();
            assert_eq!(
                metadata.metadata().unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }

    /// Bytes of pack data in one store.
    fn pack_bytes(store: &Path) -> u64 {
        std::fs::read_dir(store.join("objects/pack"))
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "pack"))
            .map(|e| e.metadata().unwrap().len())
            .sum()
    }

    async fn pins(root: &Path) -> usize {
        let listed = crate::diff_sync::capture_git(
            root,
            &["for-each-ref", "--format=%(refname)", "refs/zuse/turn/"],
            64 * 1024,
        )
        .await
        .unwrap();
        String::from_utf8(listed.stdout).unwrap().lines().count()
    }

    /// Content that does not compress, committed to the project.
    async fn commit_large_file(root: &Path) {
        let mut noise = Vec::new();
        for _ in 0..16 * 1024 {
            noise.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
        }
        std::fs::write(root.join("large.bin"), noise).unwrap();
        git(root, &["add", "."]).await;
        git(root, &["commit", "-m", "Large file"]).await;
    }

    #[tokio::test]
    async fn a_saved_turn_holds_only_what_the_commit_does_not() {
        let temp = tempfile::tempdir().unwrap();
        let (root, repos, data) = fixture(temp.path()).await;
        commit_large_file(&root).await;
        std::fs::write(root.join("a.txt"), "edited\n").unwrap();
        let saved = snapshot_tree(&repos, &root)
            .await
            .unwrap()
            .persist_latest(&data, "chat", &root, chrono::Utc::now())
            .await
            .unwrap();
        assert!(pack_bytes(&saved.store.dir) < 4096);
        assert_eq!(pins(&root).await, 1);
        // Replaced: the pack and its ref go with the last reader.
        let dir = saved.store.dir.clone();
        saved.retire();
        tokio::task::spawn_blocking(move || drop(saved))
            .await
            .unwrap();
        for _ in 0..200 {
            if !dir.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(!dir.exists());
        assert_eq!(pins(&root).await, 0);
    }

    #[tokio::test]
    async fn a_saved_turn_without_a_commit_is_complete() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-b", "main"]).await;
        std::fs::write(root.join("first.txt"), "no commit yet\n").unwrap();
        let data = temp.path().join("data");
        let repos = Repos::new(&data, "device-test");
        let saved = snapshot_tree(&repos, &root)
            .await
            .unwrap()
            .persist_latest(&data, "chat", &root, chrono::Utc::now())
            .await
            .unwrap();
        assert!(tree_paths(&root, &saved).await.contains("first.txt"));
        assert_eq!(pins(&root).await, 0);
    }

    /// Bases saved before packs left out the commit are full copies.
    async fn save_full_copy(repos: &Repos, data: &Path, chat: &str, root: &Path) -> PathBuf {
        let snapshot = snapshot_tree(repos, root).await.unwrap();
        let saved = snapshot
            .persist_full(data, chat, root, chrono::Utc::now())
            .await
            .unwrap();
        saved.store.dir.clone()
    }

    #[tokio::test]
    async fn an_old_full_copy_becomes_small_and_reads_the_same() {
        let temp = tempfile::tempdir().unwrap();
        let (root, repos, data) = fixture(temp.path()).await;
        commit_large_file(&root).await;
        std::fs::write(root.join("a.txt"), "edited\n").unwrap();
        let full = save_full_copy(&repos, &data, "chat", &root).await;
        assert!(pack_bytes(&full) > 200_000);
        // Even after the checkout moved on.
        std::fs::write(root.join("a.txt"), "later work\n").unwrap();
        git(&root, &["add", "."]).await;
        git(&root, &["commit", "-m", "Later"]).await;

        let small = persistence::shrink(&data, "chat").await.unwrap().unwrap();
        assert!(small.replaces_current(&data));
        small.publish(&data).unwrap();
        persistence::sweep_saved(&data);
        assert!(!full.exists());
        let loaded = load_saved(&data, "chat").unwrap().unwrap();
        assert!(pack_bytes(&loaded.tree.store.dir) < 4096);
        let source = crate::diff_sync::capture_git_in(
            &root,
            &["show", &format!("{}:a.txt", loaded.tree.tree())],
            1024,
            Some(&loaded.tree),
        )
        .await
        .unwrap();
        assert_eq!(source.stdout, b"edited\n");
        assert!(tree_paths(&root, &loaded.tree).await.contains("large.bin"));
        assert!(persistence::shrink(&data, "chat").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn an_old_full_copy_stays_when_its_repository_is_gone() {
        let temp = tempfile::tempdir().unwrap();
        let (root, repos, data) = fixture(temp.path()).await;
        let full = save_full_copy(&repos, &data, "chat", &root).await;
        std::fs::remove_dir_all(&root).unwrap();
        assert!(persistence::shrink(&data, "chat").await.unwrap().is_none());
        assert!(full.exists());
    }
}
