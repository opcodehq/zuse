//! Put a checkout's files back to how they were after one of a chat's turns.
//!
//! ```text
//! turn ends ─▶ point saved under the reply's id
//! restore   ─▶ plan (files, reasons) ─▶ save current state ─▶ write files
//!                                            └─ the point Undo goes back to
//! ```
//!
//! What a restore touches: tracked files and untracked files git does not
//! ignore, exactly the set a snapshot holds. It never touches the index, HEAD
//! or the branch, untracked files git ignores, submodules and nested repositories, or
//! untracked content too large for a snapshot. Undo is the same operation
//! aimed at the point saved right before the files were written.
use super::turn_snapshot::exact::{exact, write_exact};
use super::turn_snapshot::history::{self, Point, Restored};
use super::*;
use turn_snapshot::{snapshot_tree_onto, snapshot_tree_with};
use zuse_protocol::code_restore::{CodeRestorePreview, RestoreChange, RestoreFile, RestoredCode};

const MAX_LISTING_BYTES: usize = 16 * 1024 * 1024;
/// The same for every file of a tree, as much as saving one allows.
const MAX_TREE_BYTES: usize = 64 * 1024 * 1024;
/// Entries looked at to tell whether a folder in the way is empty.
const MAX_FOLDER_ENTRIES: usize = 10_000;

/// Why a restore is not offered, in words for the person.
const NOT_SAVED: &str = "The files were not saved after this message.";
const TOO_OLD: &str = "This message is too far back. Zuse keeps the files of the last 50 turns.";
const MOVED: &str = "This chat has moved to another folder since this message.";
const PRUNED: &str = "The saved files for this message are no longer in the repository.";

struct Planned {
    path: Vec<u8>,
    /// Its blob in the target, for a regular file.
    blob: Option<String>,
    change: RestoreChange,
}

struct Plan {
    /// Byte for byte, as `current` is.
    target: TreeSnapshot,
    /// The folder now, layered on the target: every path that holds is in
    /// it as it is on disk, even one that is ignored by now.
    current: TreeSnapshot,
    /// The same, as git stores it.
    stored: TreeSnapshot,
    files: Vec<Planned>,
    left_alone: Vec<String>,
}

struct Change {
    old_mode: Vec<u8>,
    new_mode: Vec<u8>,
    new_blob: Vec<u8>,
    path: Vec<u8>,
}

async fn tree_changes(
    root: &Path,
    from: &str,
    to: &str,
    objects: &TreeSnapshot,
) -> Result<Vec<Change>, EngineError> {
    let args = [
        "diff-tree",
        "-r",
        "-z",
        "--raw",
        "--no-renames",
        from,
        to,
        "--",
    ];
    let listed = capture_git_in(root, &args, MAX_LISTING_BYTES, Some(objects)).await?;
    if listed.truncated {
        return Err(EngineError::Other(
            "Too many files changed since this message to restore them.".into(),
        ));
    }
    let mut fields = listed.stdout.split(|byte| *byte == 0);
    let mut changes = Vec::new();
    while let (Some(meta), Some(path)) = (fields.next(), fields.next()) {
        // ":100644 100755 <old> <new> M"
        let mut parts = meta.split(|byte| *byte == b' ');
        let (Some(old), Some(new)) = (parts.next(), parts.next()) else {
            continue;
        };
        changes.push(Change {
            old_mode: old.strip_prefix(b":").unwrap_or(old).to_vec(),
            new_mode: new.to_vec(),
            new_blob: parts.nth(1).unwrap_or_default().to_vec(),
            path: path.to_vec(),
        });
    }
    Ok(changes)
}

/// `stored` is the target as git stores it. `created`: files the restore
/// being undone created, to be removed again.
async fn plan(
    repos: &Repos,
    root: &Path,
    target: TreeSnapshot,
    stored: &TreeSnapshot,
    created: &[Vec<u8>],
) -> Result<Plan, EngineError> {
    let stored = snapshot_tree_with(repos, root, Some(stored), created).await?;
    let current = exact(root, &stored).await?;
    let mut files = Vec::new();
    let mut left_alone: Vec<String> = Vec::new();
    for change in tree_changes(root, current.tree(), target.tree(), &current).await? {
        let submodule = [&change.old_mode, &change.new_mode]
            .iter()
            .any(|mode| mode.as_slice() == b"160000");
        if submodule || current.skips(&change.path) || target.skips(&change.path) {
            left_alone.push(String::from_utf8_lossy(&change.path).into_owned());
            continue;
        }
        files.push(Planned {
            change: if change.old_mode == b"000000" {
                RestoreChange::BroughtBack
            } else if change.new_mode == b"000000" {
                RestoreChange::Removed
            } else {
                RestoreChange::Restored
            },
            blob: change
                .new_mode
                .starts_with(b"100")
                .then(|| String::from_utf8_lossy(&change.new_blob).into_owned()),
            path: change.path,
        });
    }
    // An untracked file the ignore rules of that turn covered was not saved
    // then: its absence says nothing, so it stays, also when it is tracked by
    // now.
    let hidden = ignored_then(repos, root, &target, &files).await?;
    files.retain(|file| {
        let keep = file.change != RestoreChange::Removed
            || created.contains(&file.path)
            || !hidden.contains(&file.path);
        if !keep {
            left_alone.push(String::from_utf8_lossy(&file.path).into_owned());
        }
        keep
    });
    let profile = std::fs::canonicalize(repos.data_dir()).ok();
    for path in current.skipped() {
        if profile.as_deref() != Some(root.join(path_argument(path)).as_path()) {
            left_alone.push(String::from_utf8_lossy(path).into_owned());
        }
    }
    left_alone.sort();
    left_alone.dedup();
    let plan = Plan {
        target,
        current,
        stored,
        files,
        left_alone,
    };
    if let Some(path) = in_the_way(root, &plan.files) {
        return Err(EngineError::Other(format!(
            "“{path}” is in the way and Zuse has no copy of it. Move it, then try again."
        )));
    }
    Ok(plan)
}

/// Of the files to remove, those the target state's ignore rules cover.
async fn ignored_then(
    repos: &Repos,
    root: &Path,
    target: &TreeSnapshot,
    files: &[Planned],
) -> Result<HashSet<Vec<u8>>, EngineError> {
    let removed: Vec<u8> = files
        .iter()
        .filter(|file| file.change == RestoreChange::Removed)
        .flat_map(|file| file.path.iter().copied().chain([0]))
        .collect();
    if removed.is_empty() {
        return Ok(HashSet::new());
    }
    let listed = capture_git_in(
        root,
        &["ls-tree", "-r", "-z", "--name-only", target.tree()],
        MAX_TREE_BYTES,
        Some(target),
    )
    .await?;
    if listed.truncated {
        return Err(EngineError::Other("Too many files to restore.".into()));
    }
    let is_rules = |path: &[u8]| path.rsplit(|b| *b == b'/').next() == Some(b".gitignore");
    let rules: Vec<u8> = listed
        .stdout
        .split(|byte| *byte == 0)
        .filter(|path| is_rules(path))
        .flat_map(|path| path.iter().copied().chain([0]))
        .collect();
    // An otherwise empty folder with the target's ignore files.
    let scratch = tempfile::tempdir_in(repos.data_dir())?;
    let work = scratch.path().join("rules");
    std::fs::create_dir(&work)?;
    let prefix = format!("--prefix={}/", work.display());
    target
        .checkout_index(
            root,
            &scratch.path().join("index"),
            &["checkout-index", "-f", "-z", "--stdin", &prefix],
            rules,
        )
        .await?;
    let git_dir = capture_git(root, &["rev-parse", "--absolute-git-dir"], 16 * 1024).await?;
    let mut cmd = tokio::process::Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.as_std_mut().creation_flags(0x08000000);
    }
    cmd.current_dir(&work)
        .arg("--git-dir")
        .arg(path_argument(git_dir.stdout.trim_ascii_end()))
        .arg("--work-tree")
        .arg(&work)
        .args(["check-ignore", "--no-index", "-z", "--stdin"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let mut child = cmd.spawn()?;
    let stdin = child.stdin.take();
    let feed = async move {
        use tokio::io::AsyncWriteExt as _;
        if let Some(mut stdin) = stdin {
            stdin.write_all(&removed).await?;
        }
        Ok::<_, std::io::Error>(())
    };
    let (fed, output) = tokio::join!(feed, child.wait_with_output());
    fed?;
    let output = output?;
    // 1 means none of them is ignored.
    if !matches!(output.status.code(), Some(0 | 1)) {
        return Err(EngineError::Other(
            "Could not read the ignore rules of this message.".into(),
        ));
    }
    Ok(output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(<[u8]>::to_vec)
        .collect())
}

/// Something on disk that writing the plan would destroy without a copy: a
/// folder where a file goes, or a file where a folder goes, that holds more
/// than what the plan itself removes.
fn in_the_way(root: &Path, files: &[Planned]) -> Option<String> {
    let removed: HashSet<PathBuf> = files
        .iter()
        .filter(|file| file.change == RestoreChange::Removed)
        .map(|file| root.join(path_argument(&file.path)))
        .collect();
    let name = |path: &Path| {
        let path = path.strip_prefix(root).unwrap_or(path);
        path.to_string_lossy().into_owned()
    };
    let mut checked = HashSet::new();
    for file in files {
        if file.change == RestoreChange::Removed {
            continue;
        }
        let path = root.join(path_argument(&file.path));
        for parent in path.ancestors().skip(1) {
            if parent == root || !checked.insert(parent.to_path_buf()) {
                break;
            }
            let blocks = std::fs::symlink_metadata(parent).is_ok_and(|m| !m.is_dir());
            if blocks && !removed.contains(parent) {
                return Some(name(parent));
            }
        }
        if std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
            let kept = ignore::WalkBuilder::new(&path)
                .standard_filters(false)
                .build()
                .take(MAX_FOLDER_ENTRIES)
                .enumerate()
                .any(|(seen, entry)| {
                    seen + 1 == MAX_FOLDER_ENTRIES
                        || entry.map_or(true, |entry| {
                            !entry.file_type().is_some_and(|kind| kind.is_dir())
                                && !removed.contains(entry.path())
                        })
                });
            if kept {
                return Some(name(&path));
            }
        }
    }
    None
}

/// Remove, then write. Removing first makes room for a file that was a
/// folder, and for names that differ only in case.
async fn write_files(root: &Path, repos: &Repos, plan: &Plan) -> Result<(), EngineError> {
    let mut writes = Vec::new();
    for file in &plan.files {
        if file.change != RestoreChange::Removed {
            writes.extend_from_slice(&file.path);
            writes.push(0);
            continue;
        }
        let path = root.join(path_argument(&file.path));
        match std::fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
        for parent in path.ancestors().skip(1) {
            if parent == root || std::fs::remove_dir(parent).is_err() {
                break;
            }
        }
    }
    for file in &plan.files {
        // `in_the_way` allowed this folder only because nothing but empty
        // folders is left in it by now.
        let path = root.join(path_argument(&file.path));
        if file.change != RestoreChange::Removed
            && std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir())
        {
            remove_empty_folders(&path)?;
        }
    }
    if writes.is_empty() {
        return Ok(());
    }
    let scratch = tempfile::tempdir_in(repos.data_dir())?;
    let index = scratch.path().join("index");
    let args = ["checkout-index", "-f", "-z", "--stdin"];
    plan.target
        .checkout_index(root, &index, &args, writes)
        .await?;
    let regular: Vec<(Vec<u8>, String)> = plan
        .files
        .iter()
        .filter_map(|file| Some((file.path.clone(), file.blob.clone()?)))
        .collect();
    write_exact(root, &plan.target, &index, &regular).await
}

/// `remove_dir` refuses a folder with files, so this can only drop empty ones.
fn remove_empty_folders(path: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            remove_empty_folders(&entry.path())?;
        }
    }
    std::fs::remove_dir(path)
}

/// Write the plan and check it took. Returns the folder's state afterwards,
/// as git stores it and byte for byte, layered on the state before.
async fn apply(
    repos: &Repos,
    root: &Path,
    plan: &Plan,
) -> Result<(TreeSnapshot, TreeSnapshot), EngineError> {
    write_files(root, repos, plan).await?;
    let stored = snapshot_tree_with(repos, root, Some(&plan.stored), &plan.created()).await?;
    let after = exact(root, &stored).await?;
    // `after` can only see the target's objects through the store of
    // `current`, which is layered on it.
    let wrong: HashSet<Vec<u8>> = tree_changes(root, after.tree(), plan.target.tree(), &after)
        .await?
        .into_iter()
        .map(|change| change.path)
        .collect();
    if plan.files.iter().any(|file| wrong.contains(&file.path)) {
        return Err(EngineError::Other("some files could not be written".into()));
    }
    Ok((stored, after))
}

impl Plan {
    /// Paths that exist only once the plan is written.
    fn created(&self) -> Vec<Vec<u8>> {
        self.files
            .iter()
            .filter(|file| file.change == RestoreChange::BroughtBack)
            .map(|file| file.path.clone())
            .collect()
    }
}

/// Whether going to point `at` only undoes the chat's last restore: the files
/// are exactly as it left them.
fn takes_back_only(log: &history::Log, at: usize, plan: &Plan) -> bool {
    at + 1 == log.points.len() && log.points[at].left.as_deref() == Some(plan.current.tree())
}

fn created_by(point: &Point) -> &[Vec<u8>] {
    point
        .restored
        .as_ref()
        .map_or(&[], |restored| &restored.created)
}

impl CheckoutDiffSync {
    fn turn_gate(&self, chat_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        lock(&self.inner.turn_gates)
            .entry(chat_id.to_owned())
            .or_default()
            .clone()
    }

    /// Save the folder as `message_id` leaves it. Returns once the capture is
    /// ordered before the chat's next turn, which waits for it.
    pub async fn note_turn_end(&self, chat_id: String, cwd: String, message_id: String) {
        let gate = self.turn_gate(&chat_id).lock_owned().await;
        let this = self.clone();
        tokio::spawn(async move {
            let before = lock(&this.inner.turn_starts).remove(&chat_id);
            let saved = this.capture_turn_end(&cwd, message_id, before).await;
            // Join the history's queue before letting go of the turn gate:
            // whoever takes both next then finds this point written.
            let mut history = Box::pin(this.history_gate(&chat_id).lock_owned());
            let ready = futures::poll!(&mut history);
            drop(gate);
            let _history = match ready {
                std::task::Poll::Ready(guard) => guard,
                std::task::Poll::Pending => history.await,
            };
            // Deleted meanwhile: `forget_chat` waits for this gate, or has
            // already been here.
            if !matches!(this.inner.workspace.chat(&chat_id), Ok(Some(_))) {
                return;
            }
            let data = this.inner.repos.data_dir();
            let recorded = match saved {
                Ok((point, snapshot)) => {
                    let root = point.root.clone();
                    history::record(data, &chat_id, &root, point, &snapshot, true).await
                }
                Err(error) => Err(error),
            };
            if let Err(error) = recorded {
                tracing::debug!(chat = %chat_id, %error, "diff-sync: turn end not saved");
            }
        });
    }

    fn history_gate(&self, chat_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        lock(&self.inner.history_gates)
            .entry(chat_id.to_owned())
            .or_default()
            .clone()
    }

    async fn capture_turn_end(
        &self,
        cwd: &str,
        message_id: String,
        before: Option<TurnSnapshot>,
    ) -> Result<(Point, TreeSnapshot), EngineError> {
        let repos = &self.inner.repos;
        let root = repos.checkout_identity(Path::new(cwd)).await?.root;
        let before = before.filter(|start| start.root == root);
        let base = before.as_ref().map(|start| &start.tree);
        let after = snapshot_tree_onto(repos, &root, base).await?;
        let point = Point {
            id: message_id,
            at: chrono::Utc::now(),
            tree: exact(&root, &after).await?.tree().to_owned(),
            skipped: after.skipped().to_vec(),
            head: head(&root).await,
            branch: repos.current_branch(&root).await.ok(),
            before: base.map(|tree| tree.tree().to_owned()),
            after: Some(after.tree().to_owned()),
            left: None,
            restored: None,
            root,
        };
        Ok((point, after))
    }

    /// The saved state for `message_id` in the checkout at `root`, or why
    /// there is none.
    async fn restore_point(
        &self,
        chat_id: &str,
        root: &Path,
        message_id: &str,
    ) -> Result<(history::Log, usize, TreeSnapshot), EngineError> {
        let unavailable = |reason: &str| Err(EngineError::Other(reason.into()));
        let data = self.inner.repos.data_dir();
        let Some(log) = history::read(data, chat_id) else {
            return unavailable(NOT_SAVED);
        };
        let Some(at) = log.points.iter().position(|point| point.id == message_id) else {
            let dropped = log.dropped.iter().any(|id| id == message_id);
            return unavailable(if dropped { TOO_OLD } else { NOT_SAVED });
        };
        if log.points[at].root != root {
            return unavailable(MOVED);
        }
        let snapshot = log.snapshot(data, &log.points[at])?;
        if history::missing_objects(root, &snapshot, &log.points[at]).await {
            return unavailable(PRUNED);
        }
        Ok((log, at, snapshot))
    }

    pub async fn preview_restore(
        &self,
        chat_id: &str,
        identity: &CheckoutIdentity,
        message_id: &str,
    ) -> Result<CodeRestorePreview, EngineError> {
        let _gate = self.turn_gate(chat_id).lock_owned().await;
        let _history = self.history_gate(chat_id).lock_owned().await;
        let root = &identity.root;
        let (log, at, target) = self.restore_point(chat_id, root, message_id).await?;
        let point = &log.points[at];
        let stored = target.with_tree(point.stored().to_owned());
        let plan = plan(&self.inner.repos, root, target, &stored, created_by(point)).await?;

        // Every stretch between two recorded events since the point, and the
        // one up to now, holds changes no turn of this chat made.
        let mut outside: HashSet<Vec<u8>> = HashSet::new();
        let mut last = point.after.as_deref();
        let later = log.points[at + 1..].iter().filter(|p| &p.root == root);
        let stretches = later
            .map(|p| (p.before.as_deref(), p.after.as_deref()))
            .chain([(Some(plan.stored.tree()), None)]);
        for (before, after) in stretches {
            if let (Some(from), Some(to)) = (last, before)
                && from != to
            {
                let changed = tree_changes(root, from, to, &plan.current).await?;
                outside.extend(changed.into_iter().map(|change| change.path));
            }
            last = after;
        }
        let now = head(root).await;
        let branch = self.inner.repos.current_branch(root).await.ok();
        Ok(CodeRestorePreview {
            expected: plan.current.tree().to_owned(),
            confirm: !takes_back_only(&log, at, &plan),
            commits_kept: now != point.head,
            branch_then: point.branch.clone().filter(|_| branch != point.branch),
            files: plan
                .files
                .iter()
                .map(|file| RestoreFile {
                    path: String::from_utf8_lossy(&file.path).into_owned(),
                    change: file.change,
                    outside: outside.contains(&file.path),
                })
                .collect(),
            left_alone: plan.left_alone,
        })
    }

    /// Restore the files, having saved the current ones under `marker_id` and
    /// had `show` write the row that offers them back. `chats` are all
    /// that work in the checkout; the caller keeps them from starting a turn
    /// meanwhile. Undoing the last restore while nothing changed since loses
    /// nothing, so that saves nothing and needs no row of its own.
    #[allow(clippy::too_many_arguments)]
    pub async fn restore_code(
        &self,
        chat_id: &str,
        chats: &[String],
        identity: &CheckoutIdentity,
        message_id: &str,
        title: String,
        expected: &str,
        marker_id: &str,
        show: impl Fn(&RestoredCode) -> Result<(), EngineError> + Send + Sync,
    ) -> Result<(RestoredCode, Vec<RestoreFile>), EngineError> {
        // A turn's end is still being saved after its chat reads as idle.
        let mut gates = Vec::new();
        let all: std::collections::BTreeSet<&str> =
            chats.iter().map(String::as_str).chain([chat_id]).collect();
        for chat in all {
            gates.push(self.turn_gate(chat).lock_owned().await);
        }
        let _history = self.history_gate(chat_id).lock_owned().await;
        let inner = &self.inner;
        let root = &identity.root;
        let _discard = inner.discard_lock.lock().await;
        let (log, at, target) = self.restore_point(chat_id, root, message_id).await?;
        let from = &log.points[at];
        let stored = target.with_tree(from.stored().to_owned());
        let plan = plan(&inner.repos, root, target, &stored, created_by(from)).await?;
        if plan.current.tree() != expected {
            return Err(EngineError::Other(
                "The files changed while this was open. Close this and try again.".into(),
            ));
        }
        if plan.files.is_empty() {
            return Err(EngineError::Other("There is nothing to restore.".into()));
        }
        let plain = takes_back_only(&log, at, &plan);
        // Undoing a restore names the message that restore was for.
        let restored = match &from.restored {
            Some(earlier) => Restored {
                undone: !earlier.undone,
                created: plan.created(),
                ..earlier.clone()
            },
            None => Restored {
                message_id: message_id.to_owned(),
                title,
                undone: false,
                created: plan.created(),
            },
        };
        let answer = RestoredCode {
            marker_id: if plain { message_id } else { marker_id }.to_owned(),
            message_id: restored.message_id.clone(),
            title: restored.title.clone(),
            undone: restored.undone,
            can_undo: !plain,
        };
        let data = inner.repos.data_dir();
        let mut point = Point {
            id: marker_id.to_owned(),
            at: chrono::Utc::now(),
            tree: plan.current.tree().to_owned(),
            skipped: plan.current.skipped().to_vec(),
            head: head(root).await,
            branch: inner.repos.current_branch(root).await.ok(),
            before: Some(plan.stored.tree().to_owned()),
            after: None,
            left: None,
            restored: Some(restored),
            root: root.clone(),
        };
        if !plain {
            // On disk, and offered in the transcript, before the first file
            // changes: whatever happens next, Undo can reach it.
            history::record(data, chat_id, root, point.clone(), &plan.current, false).await?;
            show(&answer)?;
        }
        let (stored, after) = match apply(&inner.repos, root, &plan).await {
            Ok(after) => after,
            Err(error) => {
                tracing::warn!(chat = %chat_id, %error, "restoring files failed");
                let put_back = async {
                    let back = self::plan(
                        &inner.repos,
                        root,
                        plan.current.clone(),
                        &plan.stored,
                        &plan.created(),
                    )
                    .await?;
                    apply(&inner.repos, root, &back).await
                };
                let message = if put_back.await.is_ok() {
                    if !plain {
                        let row = RestoredCode {
                            undone: !answer.undone,
                            can_undo: false,
                            ..answer
                        };
                        let _ = show(&row);
                        let _ = history::remove(data, chat_id, marker_id);
                    }
                    "Some files could not be written, so nothing was changed."
                } else {
                    "Some files could not be written, and some were restored. Undo in the chat brings back the files from before."
                };
                return Err(EngineError::Other(message.into()));
            }
        };
        if plain {
            show(&answer)?;
        }
        // The files are restored either way: without this, Undo only asks
        // before it runs.
        let recorded = if plain {
            history::remove(data, chat_id, message_id)
        } else {
            point.after = Some(stored.tree().to_owned());
            point.left = Some(after.tree().to_owned());
            history::record(data, chat_id, root, point, &after, false).await
        };
        if let Err(error) = recorded {
            tracing::warn!(chat = %chat_id, %error, "restored state could not be saved");
        }
        let entry = lock(&inner.entries).get(&identity.id).cloned();
        if let Some(entry) = entry {
            let _ = sync_entry(inner, &entry).await;
            let _ = entry.kick_tx.send(());
        }
        let files = plan
            .files
            .iter()
            .map(|file| RestoreFile {
                path: String::from_utf8_lossy(&file.path).into_owned(),
                change: file.change,
                outside: false,
            })
            .collect();
        Ok((answer, files))
    }

    /// The checkout a folder is in, without asking git when it is known.
    pub(crate) async fn known_checkout(&self, cwd: &str) -> Option<CheckoutIdentity> {
        resolve_identity(&self.inner, cwd, false).await
    }

    /// A deleted chat takes its saved states with it, once nothing is writing
    /// them any more. Call it after the chat is gone from the workspace, which
    /// keeps a turn end still being saved from bringing them back.
    pub(crate) fn forget_chat(&self, chat_id: &str) {
        let (this, chat_id) = (self.clone(), chat_id.to_owned());
        tokio::spawn(async move {
            let _history = this.history_gate(&chat_id).lock_owned().await;
            history::forget(this.inner.repos.data_dir(), &chat_id);
        });
    }
}

async fn head(root: &Path) -> Option<String> {
    let head = capture_git(root, &["rev-parse", "--verify", "HEAD"], 256)
        .await
        .ok()?;
    let head = String::from_utf8_lossy(&head.stdout).trim().to_owned();
    (!head.is_empty()).then_some(head)
}
