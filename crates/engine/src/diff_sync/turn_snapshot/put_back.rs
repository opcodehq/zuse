//! Puts a worktree's files back to a saved state without losing anything.
//!
//! The state being left is saved first. After that only files that copy holds
//! are deleted or overwritten: ignored files, folders in the way, submodules
//! and anything reached through a symlink stay, and are named to the caller.
//! `HEAD` never moves.
use super::message_files::{MessageFiles, Undo};
use super::persistence::fail;
use super::*;
use crate::diff_sync::{
    CheckoutDiffSync, DiffSyncInner, apply_numstat, capture_git_in, lock, sync_entry,
};
use crate::repos::CheckoutIdentity;
use std::collections::HashSet;
use zuse_protocol::DiffFileSummary;
use zuse_protocol::rewind::MAX_LISTED_FILES;

const MAX_LISTING_BYTES: usize = 32 * 1024 * 1024;
const SUBMODULE: &str = "160000";

/// The files now, against how they were before a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FilesSince {
    /// Nothing was saved for that message.
    Unknown,
    Same,
    /// All of them counted, the first [`MAX_LISTED_FILES`] named.
    Changed {
        count: u32,
        files: Vec<DiffFileSummary>,
    },
}

/// Files that were put back, until the messages are gone too.
pub(crate) struct PutBack {
    plan: Plan,
    now: TreeSnapshot,
    staged: String,
    /// The Undo there was before.
    undone: Option<Undo>,
}

impl PutBack {
    /// What stayed as it was.
    pub(crate) fn stays(&self) -> Vec<String> {
        self.plan.stays.iter().map(|path| shown(path)).collect()
    }
}

/// A write that failed, and whether everything it did was returned.
struct Stopped {
    error: EngineError,
    returned: bool,
}

impl Stopped {
    fn new(error: EngineError, returned: Result<(), EngineError>) -> Self {
        if let Err(error) = &returned {
            tracing::warn!(%error, "files were only partly returned");
        }
        let returned = returned.is_ok();
        Self { error, returned }
    }
}

struct Change {
    path: Vec<u8>,
    /// The state being left has a file here.
    held: bool,
    /// The state being put back has one.
    wanted: bool,
    submodule: bool,
}

impl CheckoutDiffSync {
    /// Remember, in the background, the files a message's turn starts from.
    pub(in crate::diff_sync) fn keep_files_before(
        &self,
        chat: &str,
        message: &str,
        root: &Path,
        snapshot: &TreeSnapshot,
    ) {
        // Files are only ever put back in a worktree.
        if crate::workspace_host::linked_worktree_root(root).is_none() {
            return;
        }
        let inner = Arc::clone(&self.inner);
        let gate = saved_files_gate(&inner, chat);
        let (chat, message) = (chat.to_owned(), message.to_owned());
        let (root, snapshot) = (root.to_owned(), snapshot.clone());
        // Taken before the turn goes on, so reading waits for this state.
        let turn = Arc::clone(&gate).try_lock_owned();
        tokio::spawn(async move {
            let _turn = match turn {
                Ok(turn) => turn,
                Err(_) => gate.lock_owned().await,
            };
            if inner.workspace.chat_deleted(&chat) {
                return;
            }
            let kept = async {
                MessageFiles::of(inner.repos.data_dir(), &chat)?
                    .keep(&message, &root, &snapshot)
                    .await
            };
            if let Err(error) = kept.await {
                tracing::debug!(%chat, %error, "diff-sync: files before a message not kept");
            }
        });
    }

    pub(crate) async fn files_since(
        &self,
        chat: &str,
        message: &str,
        checkout: &CheckoutIdentity,
    ) -> Result<FilesSince, EngineError> {
        let gate = saved_files_gate(&self.inner, chat);
        let _gate = gate.lock().await;
        let files = MessageFiles::of(self.inner.repos.data_dir(), chat)?;
        let index = files.load()?;
        let Some(saved) = index
            .before(message)
            .filter(|saved| saved.root == checkout.root)
        else {
            return Ok(FilesSince::Unknown);
        };
        let target = files.open(saved)?;
        let now = snapshot_tree_onto(&self.inner.repos, &checkout.root, Some(&target)).await?;
        let changed = changes(&checkout.root, &now, &target).await?;
        Ok(if changed.is_empty() {
            FilesSince::Same
        } else {
            FilesSince::Changed {
                count: changed.len() as u32,
                files: summaries(&checkout.root, &changed, &target, &now).await?,
            }
        })
    }

    /// Put the files back to how they were before `message`, keeping the
    /// current ones for [`Self::undo_put_back`].
    pub(crate) async fn put_files_back(
        &self,
        chat: &str,
        message: &str,
        checkout: &CheckoutIdentity,
    ) -> Result<PutBack, EngineError> {
        let root = &checkout.root;
        let gate = saved_files_gate(&self.inner, chat);
        let _gate = gate.lock().await;
        let _exclusive = self.inner.discard_lock.lock().await;
        let files = MessageFiles::of(self.inner.repos.data_dir(), chat)?;
        let mut index = files.load()?;
        let saved = index
            .before(message)
            .filter(|saved| &saved.root == root)
            .cloned()
            .ok_or_else(|| fail("The files from before this message were not saved."))?;
        let target = files.open(&saved)?;
        let now = snapshot_tree_onto(&self.inner.repos, root, Some(&target)).await?;
        let staged = staged_tree(root, &now).await?;
        // Going back twice in a row: one Undo returns to the first state, so
        // what was edited in between has no copy and must stay.
        let undone = index.undo.clone();
        let previous = index.undo.take().filter(|undo| &undo.before.root == root);
        let mut plan = Plan::new(root, &now, &target).await?;
        let edited = match &previous {
            Some(previous) => {
                let put_back = files.open(&previous.put_back)?;
                previous.edited_since(root, &now, &put_back).await?
            }
            None => HashSet::new(),
        };
        plan.leave(|change| edited.contains(&change.path));
        let before = match previous {
            Some(previous) => previous.before,
            None => files.pack(root, &now, Some(staged.clone())).await?,
        };
        index.undo = Some(Undo {
            before,
            put_back: saved,
            edited,
        });
        files.save(&index)?;
        let written = plan.write(root, &now, &target, None, &staged).await;
        self.republish(checkout).await;
        if let Err(stopped) = written {
            // Otherwise the copy stays, for the Undo of the next try.
            if stopped.returned {
                index.undo = undone;
                files.save(&index)?;
            }
            return Err(stopped.error);
        }
        // Too large to save, and new since the message.
        let unsaved = now.skipped.iter().filter(|p| !target.skipped.contains(p));
        plan.stays.extend(unsaved.cloned());
        Ok(PutBack {
            plan,
            now,
            staged,
            undone,
        })
    }

    /// The messages stayed after all: return the files to where they were just
    /// before `put_back`. The Undo of an earlier step back is still there.
    pub(crate) async fn take_files_back(
        &self,
        chat: &str,
        checkout: &CheckoutIdentity,
        put_back: PutBack,
    ) -> Result<(), EngineError> {
        let gate = saved_files_gate(&self.inner, chat);
        let _gate = gate.lock().await;
        let _exclusive = self.inner.discard_lock.lock().await;
        let PutBack { plan, now, .. } = &put_back;
        let returned = plan.take_back(&checkout.root, now, &put_back.staged).await;
        self.republish(checkout).await;
        returned?;
        let files = MessageFiles::of(self.inner.repos.data_dir(), chat)?;
        let mut index = files.load()?;
        index.undo = put_back.undone;
        files.save(&index)
    }

    /// Return the files to where they were before [`Self::put_files_back`],
    /// except those edited since. Nothing to do when none were put back.
    pub(crate) async fn undo_put_back(
        &self,
        chat: &str,
        checkout: &CheckoutIdentity,
    ) -> Result<Vec<String>, EngineError> {
        let root = &checkout.root;
        let gate = saved_files_gate(&self.inner, chat);
        let _gate = gate.lock().await;
        let _exclusive = self.inner.discard_lock.lock().await;
        let files = MessageFiles::of(self.inner.repos.data_dir(), chat)?;
        let mut index = files.load()?;
        let Some(undo) = index.undo.take().filter(|undo| &undo.before.root == root) else {
            return Ok(Vec::new());
        };
        let target = files.open(&undo.before)?;
        let now = snapshot_tree_onto(&self.inner.repos, root, Some(&target)).await?;
        let staged = staged_tree(root, &now).await?;
        let mut plan = Plan::new(root, &now, &target).await?;
        let put_back = files.open(&undo.put_back)?;
        let edited = undo.edited_since(root, &now, &put_back).await?;
        plan.leave(|change| edited.contains(&change.path));
        let written = plan
            .write(root, &now, &target, undo.before.staged.as_deref(), &staged)
            .await;
        self.republish(checkout).await;
        written.map_err(|stopped| stopped.error)?;
        files.save(&index)?;
        Ok(plan.stays.iter().map(|path| shown(path)).collect())
    }

    /// Whether Git is waiting for conflicts to be solved.
    pub(crate) async fn has_conflicts(&self, root: &Path) -> Result<bool, EngineError> {
        let unmerged = capture_git(root, &["ls-files", "--unmerged"], 1024).await?;
        Ok(!unmerged.stdout.is_empty())
    }

    async fn republish(&self, checkout: &CheckoutIdentity) {
        let entry = lock(&self.inner.entries).get(&checkout.id).cloned();
        if let Some(entry) = entry {
            let _ = sync_entry(&self.inner, &entry).await;
            let _ = entry.kick_tx.send(());
        }
    }
}

fn saved_files_gate(inner: &DiffSyncInner, chat: &str) -> Arc<tokio::sync::Mutex<()>> {
    lock(&inner.persist_gates)
        .entry(format!("{chat}/messages"))
        .or_default()
        .clone()
}

pub(super) async fn forget_message_files(inner: &DiffSyncInner, chat: &str) {
    let gate = saved_files_gate(inner, chat);
    let _gate = gate.lock().await;
    if let Ok(files) = MessageFiles::of(inner.repos.data_dir(), chat) {
        files.forget();
    }
}

/// Nothing was sent in this chat for `unused`: free what only a later step
/// back could need.
pub(super) async fn expire_message_files(inner: &DiffSyncInner, chat: &str, unused: Duration) {
    let gate = saved_files_gate(inner, chat);
    let _gate = gate.lock().await;
    let files = MessageFiles::of(inner.repos.data_dir(), chat);
    if let Err(error) = files.and_then(|files| files.expire(unused)) {
        tracing::debug!(%chat, %error, "diff-sync: old files before messages kept");
    }
}

impl Undo {
    /// The files that no longer are what going back made them, `edited` ones
    /// from between two steps back included. There is no other copy of those.
    async fn edited_since(
        &self,
        root: &Path,
        now: &TreeSnapshot,
        put_back: &TreeSnapshot,
    ) -> Result<HashSet<Vec<u8>>, EngineError> {
        let changed = changes(root, now, put_back).await?;
        let mut edited = self.edited.clone();
        edited.extend(changed.into_iter().map(|change| change.path));
        Ok(edited)
    }
}

/// What to write to get from one state to another, and what to leave alone.
struct Plan {
    changes: Vec<Change>,
    stays: Vec<Vec<u8>>,
}

impl Plan {
    async fn new(root: &Path, now: &TreeSnapshot, to: &TreeSnapshot) -> Result<Self, EngineError> {
        let (submodules, changes): (Vec<_>, Vec<_>) = changes(root, now, to)
            .await?
            .into_iter()
            .partition(|change| change.submodule);
        Ok(Self {
            changes,
            stays: submodules.into_iter().map(|change| change.path).collect(),
        })
    }

    fn leave(&mut self, mut stays: impl FnMut(&Change) -> bool) {
        let (left, changes) = std::mem::take(&mut self.changes)
            .into_iter()
            .partition(|change| stays(change));
        self.changes = changes;
        let left: Vec<Change> = left;
        self.stays
            .extend(left.into_iter().map(|change| change.path));
    }

    /// Make the changes, or none: a failure returns to `now`. The written
    /// files are staged as `staged` has them (nothing staged when `None`).
    async fn write(
        &mut self,
        root: &Path,
        now: &TreeSnapshot,
        to: &TreeSnapshot,
        staged: Option<&str>,
        staged_now: &str,
    ) -> Result<(), Stopped> {
        // Look at everything to delete before deleting anything.
        self.leave(|change| {
            let full = root.join(path_argument(&change.path));
            !change.wanted
                && std::fs::symlink_metadata(&full)
                    .is_ok_and(|found| found.is_dir() || !real_folders(root, &full))
        });
        // Deleting first turns `a` into `a/b`, and the other way round.
        if let Err(error) = self.delete(root, |change| !change.wanted) {
            let returned = self.check_out(root, now, now, |change| !change.wanted);
            return Err(Stopped::new(error, returned.await));
        }
        self.leave(|change| {
            let full = root.join(path_argument(&change.path));
            change.wanted
                && !(real_folders(root, &full)
                    && match std::fs::symlink_metadata(&full) {
                        Err(_) => true,
                        Ok(found) => change.held && !found.is_dir(),
                    })
        });
        let written = async {
            self.check_out(root, now, to, |change| change.wanted)
                .await?;
            self.stage(root, now, staged).await
        };
        match written.await {
            Ok(()) => Ok(()),
            Err(error) => {
                let returned = self.take_back(root, now, staged_now).await;
                Err(Stopped::new(error, returned))
            }
        }
    }

    /// Return every file that was written to `now`.
    async fn take_back(
        &self,
        root: &Path,
        now: &TreeSnapshot,
        staged: &str,
    ) -> Result<(), EngineError> {
        // `write` looked at everything else: a new file here is ours.
        let deleted = self.delete(root, |change| !change.held);
        self.check_out(root, now, now, |change| change.held).await?;
        self.stage(root, now, Some(staged)).await?;
        deleted
    }

    fn delete(&self, root: &Path, gone: impl Fn(&Change) -> bool) -> Result<(), EngineError> {
        for change in self.changes.iter().filter(|change| gone(change)) {
            let full = root.join(path_argument(&change.path));
            match std::fs::remove_file(&full) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(error.into());
                }
                _ => remove_empty_parents(root, &full),
            }
        }
        Ok(())
    }

    async fn check_out(
        &self,
        root: &Path,
        now: &TreeSnapshot,
        from: &TreeSnapshot,
        wanted: impl Fn(&Change) -> bool,
    ) -> Result<(), EngineError> {
        let wanted = nul_list(self.changes.iter().filter(|change| wanted(change)));
        if wanted.is_empty() {
            return Ok(());
        }
        let index = now.store.dir.join("index");
        let both = with_objects_of(now, from);
        run(root, &both, Some(&index), &["read-tree", from.tree()], None).await?;
        let args = ["checkout-index", "-f", "-q", "-z", "--stdin"];
        let written = run(root, &both, Some(&index), &args, Some(wanted)).await;
        let _ = std::fs::remove_file(&index);
        written
    }

    async fn stage(
        &self,
        root: &Path,
        now: &TreeSnapshot,
        tree: Option<&str>,
    ) -> Result<(), EngineError> {
        let paths = nul_list(self.changes.iter());
        if paths.is_empty() {
            return Ok(());
        }
        let mut args = vec!["--literal-pathspecs", "reset", "-q"];
        args.extend(tree);
        args.extend(["--pathspec-from-file=-", "--pathspec-file-nul"]);
        run(root, &now.store, None, &args, Some(paths)).await
    }
}

fn nul_list<'a>(changes: impl Iterator<Item = &'a Change>) -> Vec<u8> {
    let mut list = Vec::new();
    for change in changes {
        list.extend_from_slice(&change.path);
        list.push(0);
    }
    list
}

/// Every folder between `root` and `path` is a real one, or not there yet.
fn real_folders(root: &Path, path: &Path) -> bool {
    path.ancestors()
        .skip(1)
        .take_while(|folder| *folder != root)
        .all(|folder| match std::fs::symlink_metadata(folder) {
            Ok(found) => found.is_dir(),
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        })
}

fn remove_empty_parents(root: &Path, path: &Path) {
    for folder in path.ancestors().skip(1).take_while(|f| *f != root) {
        if std::fs::remove_dir(folder).is_err() {
            break;
        }
    }
}

/// The index as a tree, written beside `snapshot` from a copy: the real index
/// must not learn of trees only that store holds. Fails while a merge has
/// unsolved conflicts.
async fn staged_tree(root: &Path, snapshot: &TreeSnapshot) -> Result<String, EngineError> {
    let path = capture_git(
        root,
        &["rev-parse", "--path-format=absolute", "--git-path", "index"],
        16 * 1024,
    )
    .await?;
    let copy = snapshot.store.dir.join("staged");
    match std::fs::copy(path_argument(path.stdout.trim_ascii_end()), &copy) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    let written = snapshot_git(root, &snapshot.store, Some(&copy), &["write-tree"], None).await?;
    let _ = std::fs::remove_file(&copy);
    if !written.status.success() {
        return Err(fail("Solve the conflicts in this worktree first."));
    }
    Ok(String::from_utf8_lossy(&written.stdout).trim().to_owned())
}

async fn changes(
    root: &Path,
    from: &TreeSnapshot,
    to: &TreeSnapshot,
) -> Result<Vec<Change>, EngineError> {
    let both = reading_both(from, to);
    let listed = capture_git_in(
        root,
        &[
            "diff-tree",
            "-r",
            "-z",
            "--raw",
            "--no-renames",
            from.tree(),
            to.tree(),
        ],
        MAX_LISTING_BYTES,
        Some(&both),
    )
    .await?;
    if listed.truncated {
        return Err(fail("Too many files changed to put them back."));
    }
    // `:<mode> <mode> <id> <id> <status>`, then the path.
    let mut fields = listed.stdout.split(|byte| *byte == 0);
    let mut changes = Vec::new();
    while let (Some(meta), Some(path)) = (fields.next(), fields.next()) {
        let meta = String::from_utf8_lossy(meta);
        let mut modes = meta.trim_start_matches(':').split(' ');
        let (Some(old), Some(new)) = (modes.next(), modes.next()) else {
            return Err(fail("Git returned an unreadable file list."));
        };
        changes.push(Change {
            path: path.to_vec(),
            held: old != "000000",
            wanted: new != "000000",
            submodule: old == SUBMODULE || new == SUBMODULE,
        });
    }
    changes.retain(|change| !from.skips(&change.path) && !to.skips(&change.path));
    Ok(changes)
}

/// The first of `changed`, with the lines added and removed since `saved`.
async fn summaries(
    root: &Path,
    changed: &[Change],
    saved: &TreeSnapshot,
    now: &TreeSnapshot,
) -> Result<Vec<DiffFileSummary>, EngineError> {
    let named = &changed[..changed.len().min(MAX_LISTED_FILES)];
    let mut files: Vec<_> = named
        .iter()
        .map(|change| DiffFileSummary {
            path: shown(&change.path),
            old_path: None,
            status: match (change.wanted, change.held) {
                (false, _) => "A",
                (_, false) => "D",
                _ => "M",
            }
            .into(),
            additions: 0,
            deletions: 0,
            binary: false,
        })
        .collect();
    let both = reading_both(saved, now);
    let paths: Vec<_> = named.iter().map(|change| change.path.clone()).collect();
    for batch in path_batches(&paths, MAX_PATH_ARGUMENT_BYTES) {
        let options = "--literal-pathspecs diff-tree -r -z --numstat --no-renames";
        let mut args: Vec<OsString> = options.split(' ').map(Into::into).collect();
        args.extend([saved.tree(), now.tree(), "--"].map(OsString::from));
        args.extend(batch.iter().map(|path| path_argument(path)));
        let counted = capture_git_in(root, &args, MAX_LISTING_BYTES, Some(&both)).await?;
        apply_numstat(&mut files, &counted.stdout);
    }
    Ok(files)
}

/// `first`, for a command that reads `second`'s tree too.
fn reading_both(first: &TreeSnapshot, second: &TreeSnapshot) -> TreeSnapshot {
    TreeSnapshot {
        tree: first.tree.clone(),
        store: Arc::new(with_objects_of(first, second)),
        skipped: first.skipped.clone(),
    }
}

/// `first`'s store, reading `second`'s objects too. It owns no files.
fn with_objects_of(first: &TreeSnapshot, second: &TreeSnapshot) -> ObjectStore {
    let mut alternates = first.store.alternates.clone();
    alternates.push(ALTERNATES_SEPARATOR.to_string());
    alternates.push(alternates_value(&[&second.store.objects_dir()]));
    alternates.push(ALTERNATES_SEPARATOR.to_string());
    alternates.push(&second.store.alternates);
    ObjectStore {
        dir: first.store.dir.clone(),
        alternates,
        _base: Some(first.store.clone()),
        persistent: AtomicBool::new(true),
    }
}

async fn run(
    root: &Path,
    store: &ObjectStore,
    index: Option<&Path>,
    args: &[&str],
    stdin: Option<Vec<u8>>,
) -> Result<(), EngineError> {
    let output = snapshot_git(root, store, index, args, stdin).await?;
    if output.status.success() {
        return Ok(());
    }
    Err(EngineError::Other(format!(
        "git: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    )))
}

fn shown(path: &[u8]) -> String {
    String::from_utf8_lossy(path).into_owned()
}
