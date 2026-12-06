//! Checkpoint format 2: moves a chat's work onto a checkout of the same
//! repository that the destination fetched from the Git host itself.
//!
//! The bundle carries only history the Git host may not have yet: commits
//! since the newest commit a remote-tracking ref already holds (the merge-base
//! with the branch's remote ref, or with the default branch), plus a
//! stash-shaped commit `W` whose parents are `HEAD`, the index commit `I` and,
//! when there are any, the untracked-files commit `U`. Staged, unstaged and
//! untracked work therefore come back exactly as they were.
//!
//! Capture never changes the source branch, index, worktree or stash. It writes
//! Git objects and removes the one temporary ref it creates for the bundle.
//!
//! What stays behind, and is listed in [`Manifest::left_behind`]: files the
//! repository ignores, untracked files over [`MAX_UNTRACKED_FILE_BYTES`],
//! symbolic links that point outside the repository, nested repositories,
//! changed Git LFS files (committed ones move as pointers), file names that
//! are not UTF-8, and anything outside the repository.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs,
    io::{Read, Seek, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub const FORMAT: u32 = 2;
/// Total transport size. Direct multipart uploads carry this in parts.
pub const MAX_BYTES: u64 = 200 * 1024 * 1024;
/// Untracked files larger than this stay on the source.
pub const MAX_UNTRACKED_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_UNTRACKED_FILES: usize = 10_000;
/// Listing every ignored file (a `node_modules` tree) would bury the note.
const MAX_LISTED_IGNORED: usize = 50;
const MAX_ATTACHMENTS: usize = 16;
const MAX_ENTRIES: usize = 8 + MAX_ATTACHMENTS;
const MANIFEST: &str = "manifest.json";
const BUNDLE: &str = "repository.bundle";
const ATTACHMENTS: &str = "attachments/";
const MAX_MANIFEST_BYTES: u64 = 64 * 1024 * 1024;
/// Restored history stays reachable under this ref, so a later move back can
/// find the checkpoint without the original upload.
pub const RECEIVED_REF_PREFIX: &str = "refs/zuse/handoff/received/";
const TOO_LARGE: &str = "Chat history and project changes exceed the 200 MB handoff limit";

/// Why a path did not move.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LeftReason {
    /// Matched by `.gitignore` or `info/exclude`, such as `.env` or `node_modules`.
    Ignored,
    /// Untracked and larger than 2 MB.
    LargeUntracked,
    /// A symbolic link whose target is outside the repository.
    OutsideLink,
    /// Another Git repository inside this one.
    NestedRepository,
    /// A changed file stored with Git LFS. Its committed pointer still moves.
    LfsChange,
    /// The name is not valid UTF-8.
    UnreadableName,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LeftBehind {
    pub path: String,
    pub reason: LeftReason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
}

/// Paths that moved, for the note the agent receives on the destination.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Moved {
    /// Commits since the base the destination fetches from the Git host.
    pub commits: u32,
    pub staged: Vec<String>,
    pub unstaged: Vec<String>,
    pub untracked: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Manifest {
    pub version: u32,
    pub head: String,
    /// Tree of `HEAD` and of the worktree at capture. A move back compares
    /// these against the source checkout to decide whether it is unchanged.
    pub head_tree: String,
    pub worktree_tree: String,
    pub index_tree: String,
    pub branch: Option<String>,
    /// The newest commit a remote-tracking ref held at capture. `None` when the
    /// Git host has none of this history; the bundle then carries all of it.
    pub base: Option<String>,
    /// The remote-tracking ref `base` came from, such as `origin/main`.
    pub base_ref: Option<String>,
    /// Stash-shaped commit: parents `head`, the index commit and, if any,
    /// the untracked commit.
    pub checkpoint: String,
    pub bundle_ref: String,
    /// Relative to the repository root.
    pub cwd: String,
    /// Absolute repository root on the source, for rewriting recorded paths.
    pub source_root: String,
    pub intent_to_add: Vec<String>,
    pub moved: Moved,
    pub left_behind: Vec<LeftBehind>,
    /// Ignored entries beyond the listed ones.
    #[serde(default)]
    pub ignored_more: u32,
    /// Caller-owned conversation checkpoint.
    pub conversation: serde_json::Value,
    /// Caller-owned files, such as an agent's native session log.
    pub attachments: Vec<String>,
}

/// A checkpoint archive on disk.
pub struct Checkpoint {
    pub file: tempfile::NamedTempFile,
    pub sha256: String,
    pub size_bytes: u64,
    pub manifest: Manifest,
}

pub struct Attachment {
    pub name: String,
    pub bytes: Vec<u8>,
}

fn command(root: &Path) -> Command {
    let mut command = crate::command(root);
    for (key, value) in [
        ("GIT_AUTHOR_NAME", "Zuse"),
        ("GIT_AUTHOR_EMAIL", "handoff@zuse.invalid"),
        ("GIT_COMMITTER_NAME", "Zuse"),
        ("GIT_COMMITTER_EMAIL", "handoff@zuse.invalid"),
        ("GIT_AUTHOR_DATE", "1970-01-01T00:00:00Z"),
        ("GIT_COMMITTER_DATE", "1970-01-01T00:00:00Z"),
        ("GIT_TERMINAL_PROMPT", "0"),
        ("LC_ALL", "C"),
    ] {
        command.env(key, value);
    }
    command
}

fn run(mut command: Command, what: &str) -> Result<Vec<u8>> {
    let output = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .with_context(|| format!("Git could not {what}"))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        let detail = detail.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
        bail!("Git could not {what}: {}", detail.trim());
    }
    Ok(output.stdout)
}

fn git(root: &Path, args: &[&str], what: &str) -> Result<Vec<u8>> {
    let mut command = command(root);
    command.args(args);
    run(command, what)
}

fn git_index(root: &Path, index: &Path, args: &[&str], what: &str) -> Result<Vec<u8>> {
    let mut command = command(root);
    command.env("GIT_INDEX_FILE", index).args(args);
    run(command, what)
}

fn git_stdin(root: &Path, index: Option<&Path>, args: &[&str], input: &[u8]) -> Result<Vec<u8>> {
    let mut command = command(root);
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    let mut child = command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stdin = child.stdin.take().context("Missing git input")?;
    let input = input.to_vec();
    let writer = std::thread::spawn(move || stdin.write_all(&input));
    let output = child.wait_with_output()?;
    let _ = writer.join();
    ensure!(
        output.status.success(),
        "Git could not prepare the checkpoint: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(output.stdout)
}

fn line(bytes: Vec<u8>) -> Result<String> {
    Ok(String::from_utf8(bytes)?.trim().to_owned())
}

fn oid(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn names(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes.split(|b| *b == 0).filter(|e| !e.is_empty())
}

fn utf8_names(bytes: &[u8]) -> Vec<String> {
    names(bytes)
        .map(|n| String::from_utf8_lossy(n).into_owned())
        .collect()
}

fn git_path(root: &Path, name: &str) -> Result<PathBuf> {
    let path = PathBuf::from(line(git(
        root,
        &["rev-parse", "--git-path", name],
        "find the repository",
    )?)?);
    Ok(if path.is_absolute() {
        path
    } else {
        root.join(path)
    })
}

/// A merge, rebase, cherry-pick, revert or bisect leaves state that a
/// checkpoint cannot carry faithfully.
fn refuse_operation_in_progress(root: &Path) -> Result<()> {
    for (name, operation) in [
        ("MERGE_HEAD", "merge"),
        ("rebase-merge", "rebase"),
        ("rebase-apply", "rebase"),
        ("CHERRY_PICK_HEAD", "cherry-pick"),
        ("REVERT_HEAD", "revert"),
        ("BISECT_LOG", "bisect"),
    ] {
        if fs::symlink_metadata(git_path(root, name)?).is_ok() {
            bail!("Finish or abort the {operation} in progress before handing off");
        }
    }
    Ok(())
}

/// Whether a link stored at `path` (repository-relative) with `target`
/// resolves outside the repository. Absolute targets always do.
pub fn link_escapes(path: &str, target: &[u8]) -> bool {
    let Ok(target) = std::str::from_utf8(target) else {
        return true;
    };
    if target.is_empty() || target.starts_with('/') || target.starts_with('\\') {
        return true;
    }
    if target.contains(':') || target.contains('\\') {
        return true;
    }
    let mut depth: Vec<&str> = path.split('/').collect();
    depth.pop();
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if depth.pop().is_none() {
                    return true;
                }
            }
            other => depth.push(other),
        }
    }
    false
}

fn ref_exists(root: &Path, name: &str) -> bool {
    let mut command = command(root);
    command
        .args([
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{name}^{{commit}}"),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command.status().is_ok_and(|s| s.success())
}

/// The newest commit a remote-tracking ref holds: merge-base with the branch's
/// upstream, then `origin/<branch>`, then the remote default branch.
fn base(root: &Path, branch: Option<&str>) -> Result<(Option<String>, Option<String>)> {
    let mut candidates = Vec::new();
    if let Some(branch) = branch {
        if let Ok(upstream) = git(
            root,
            &[
                "rev-parse",
                "--abbrev-ref",
                "--symbolic-full-name",
                &format!("{branch}@{{upstream}}"),
            ],
            "read the upstream",
        ) && let Ok(upstream) = line(upstream)
            && !upstream.is_empty()
        {
            candidates.push(upstream);
        }
        candidates.push(format!("origin/{branch}"));
    }
    if let Ok(default) = git(
        root,
        &[
            "symbolic-ref",
            "--quiet",
            "--short",
            "refs/remotes/origin/HEAD",
        ],
        "read the default branch",
    ) && let Ok(default) = line(default)
        && !default.is_empty()
    {
        candidates.push(default);
    }
    candidates.extend(["origin/main".to_owned(), "origin/master".to_owned()]);
    let mut seen = HashSet::new();
    for candidate in candidates {
        if !seen.insert(candidate.clone())
            || !ref_exists(root, &format!("refs/remotes/{candidate}"))
        {
            continue;
        }
        if let Ok(found) = git(
            root,
            &["merge-base", "HEAD", &format!("refs/remotes/{candidate}")],
            "find the base",
        ) {
            let found = line(found)?;
            if oid(&found) {
                return Ok((Some(found), Some(candidate)));
            }
        }
    }
    Ok((None, None))
}

fn lfs_paths(root: &Path, paths: &[String]) -> Result<HashSet<String>> {
    if paths.is_empty() {
        return Ok(HashSet::new());
    }
    let mut input = Vec::new();
    for path in paths {
        input.extend_from_slice(path.as_bytes());
        input.push(0);
    }
    let output = git_stdin(
        root,
        None,
        &["check-attr", "-z", "--stdin", "filter"],
        &input,
    )?;
    let fields: Vec<&[u8]> = output.split(|b| *b == 0).collect();
    let mut found = HashSet::new();
    for triple in fields.chunks(3) {
        if let [path, _, value] = triple
            && *value == b"lfs"
        {
            found.insert(String::from_utf8_lossy(path).into_owned());
        }
    }
    Ok(found)
}

/// `(mode, object)` for `path` in `tree`, or `None` when absent.
fn tree_entry(root: &Path, tree: &str, path: &str) -> Result<Option<(String, String)>> {
    let output = git(root, &["ls-tree", "-z", tree, "--", path], "read a tree")?;
    let Some(entry) = names(&output).next() else {
        return Ok(None);
    };
    let entry = std::str::from_utf8(entry)?;
    let mut fields = entry.split(['\t', ' ']);
    let mode = fields.next().context("Invalid tree")?.to_owned();
    fields.next();
    let object = fields.next().context("Invalid tree")?.to_owned();
    Ok(Some((mode, object)))
}

/// Put `path` in the temporary index back to its entry in `tree`.
fn keep_previous(root: &Path, index: &Path, tree: &str, path: &str) -> Result<()> {
    match tree_entry(root, tree, path)? {
        Some((mode, object)) => git_index(
            root,
            index,
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("{mode},{object},{path}"),
            ],
            "keep a file's earlier version",
        ),
        None => git_index(
            root,
            index,
            &["update-index", "--force-remove", "--", path],
            "leave a file behind",
        ),
    }?;
    Ok(())
}

fn changed(root: &Path, index: &Path, against: &str) -> Result<Vec<u8>> {
    git_index(
        root,
        index,
        &[
            "diff-index",
            "--cached",
            "--no-renames",
            "-z",
            "--name-only",
            against,
            "--",
        ],
        "list changes",
    )
}

/// Keep paths in `index` from `previous` where the new entry is a link that
/// escapes the repository, or a changed LFS file.
fn filter_changes(
    root: &Path,
    index: &Path,
    previous: &str,
    left: &mut Vec<LeftBehind>,
) -> Result<()> {
    let paths: Vec<String> = utf8_names(&changed(root, index, previous)?);
    let lfs = lfs_paths(root, &paths)?;
    let tree = line(git_index(
        root,
        index,
        &["write-tree"],
        "record the changes",
    )?)?;
    for path in paths {
        let entry = tree_entry(root, &tree, &path)?;
        let reason = match &entry {
            Some((mode, object)) if mode == "120000" => {
                let target = git(root, &["cat-file", "blob", object], "read a link")?;
                link_escapes(&path, &target).then_some(LeftReason::OutsideLink)
            }
            Some(_) if lfs.contains(&path) => Some(LeftReason::LfsChange),
            _ => None,
        };
        if let Some(reason) = reason {
            keep_previous(root, index, previous, &path)?;
            if !left.iter().any(|l| l.path == path) {
                left.push(LeftBehind {
                    path,
                    reason,
                    bytes: None,
                });
            }
        }
    }
    Ok(())
}

fn ignored(root: &Path) -> Result<(Vec<LeftBehind>, u32)> {
    let output = git(
        root,
        &[
            "ls-files",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
            "--no-empty-directory",
            "-z",
        ],
        "list ignored files",
    )?;
    let mut listed = Vec::new();
    let mut more = 0u32;
    for name in names(&output) {
        if listed.len() < MAX_LISTED_IGNORED {
            listed.push(LeftBehind {
                path: String::from_utf8_lossy(name).into_owned(),
                reason: LeftReason::Ignored,
                bytes: None,
            });
        } else {
            more = more.saturating_add(1);
        }
    }
    Ok((listed, more))
}

fn sha256_file(file: &mut fs::File) -> Result<String> {
    file.rewind()?;
    let mut hasher = Sha256::new();
    std::io::copy(file, &mut hasher)?;
    file.rewind()?;
    Ok(format!("{:x}", hasher.finalize()))
}

/// Capture a chat's repository for a move. The caller stops every writer first.
pub fn capture(
    cwd: &Path,
    conversation: serde_json::Value,
    attachments: Vec<Attachment>,
) -> Result<Checkpoint> {
    ensure!(cwd.is_dir(), "This chat's folder no longer exists");
    ensure!(
        attachments.len() <= MAX_ATTACHMENTS,
        "Too many checkpoint attachments"
    );
    for attachment in &attachments {
        crate::path(&attachment.name)?;
        ensure!(!attachment.name.contains('/'), "Invalid attachment name");
    }
    let root = PathBuf::from(line(
        git(
            cwd,
            &["rev-parse", "--show-toplevel"],
            "find the repository",
        )
        .map_err(|_| anyhow::anyhow!("This chat's folder is not a Git repository"))?,
    )?);
    let root = fs::canonicalize(root)?;
    let relative = fs::canonicalize(cwd)?
        .strip_prefix(&root)?
        .to_str()
        .context("This chat's folder name is not valid UTF-8")?
        .replace('\\', "/");
    let source_root = root
        .to_str()
        .context("This repository's folder name is not valid UTF-8")?
        .to_owned();
    refuse_operation_in_progress(&root)?;
    let head = line(
        git(
            &root,
            &["rev-parse", "--verify", "HEAD^{commit}"],
            "read HEAD",
        )
        .map_err(|_| anyhow::anyhow!("Commit at least once before handing off"))?,
    )?;
    let head_tree = line(git(&root, &["rev-parse", "HEAD^{tree}"], "read HEAD")?)?;
    let branch = line(git(
        &root,
        &["rev-parse", "--abbrev-ref", "HEAD"],
        "read the branch",
    )?)?;
    let branch = (branch != "HEAD").then_some(branch);
    let unmerged = git(&root, &["ls-files", "--unmerged", "-z"], "read the index")?;
    ensure!(
        unmerged.is_empty(),
        "Resolve merge conflicts before handing off"
    );

    let scratch = tempfile::tempdir()?;
    let real_index = git_path(&root, "index")?;
    let index = scratch.path().join("index");
    if real_index.is_file() {
        fs::copy(&real_index, &index)?;
    } else {
        git_index(&root, &index, &["read-tree", "HEAD"], "read HEAD")?;
    }
    let mut left = Vec::new();

    // I: the index as staged. Intent-to-add entries are not part of a tree;
    // the manifest lists them so the destination records them again.
    let intent_to_add = utf8_names(&git(
        &root,
        &[
            "diff",
            "--name-only",
            "--no-renames",
            "--diff-filter=A",
            "-z",
            "--",
        ],
        "list intent-to-add files",
    )?);
    filter_changes(&root, &index, &head, &mut left)?;
    let index_tree = line(git_index(
        &root,
        &index,
        &["write-tree"],
        "record staged changes",
    )?)?;
    let intent_to_add: Vec<String> = intent_to_add
        .into_iter()
        .filter(|path| {
            tree_entry(&root, &index_tree, path)
                .ok()
                .flatten()
                .is_none()
        })
        .collect();

    // W: tracked files as they are in the worktree.
    git_index(
        &root,
        &index,
        &["add", "-u", "--", "."],
        "record unstaged changes",
    )?;
    filter_changes(&root, &index, &index_tree, &mut left)?;
    let worktree_tree = line(git_index(
        &root,
        &index,
        &["write-tree"],
        "record unstaged changes",
    )?)?;

    // U: untracked, non-ignored files.
    let mut untracked = Vec::new();
    let output = git(
        &root,
        &["ls-files", "--others", "--exclude-standard", "-z"],
        "list untracked files",
    )?;
    for raw in names(&output) {
        let Ok(name) = std::str::from_utf8(raw) else {
            left.push(LeftBehind {
                path: String::from_utf8_lossy(raw).into_owned(),
                reason: LeftReason::UnreadableName,
                bytes: None,
            });
            continue;
        };
        if let Some(folder) = name.strip_suffix('/') {
            left.push(LeftBehind {
                path: folder.to_owned(),
                reason: LeftReason::NestedRepository,
                bytes: None,
            });
            continue;
        }
        crate::path(name)?;
        let metadata = fs::symlink_metadata(root.join(name))?;
        if metadata.file_type().is_symlink() {
            let target = fs::read_link(root.join(name))?;
            let target = target.to_string_lossy();
            if link_escapes(name, target.as_bytes()) {
                left.push(LeftBehind {
                    path: name.to_owned(),
                    reason: LeftReason::OutsideLink,
                    bytes: None,
                });
                continue;
            }
        } else if !metadata.is_file() {
            continue;
        } else if metadata.len() > MAX_UNTRACKED_FILE_BYTES {
            left.push(LeftBehind {
                path: name.to_owned(),
                reason: LeftReason::LargeUntracked,
                bytes: Some(metadata.len()),
            });
            continue;
        }
        untracked.push(name.to_owned());
    }
    ensure!(
        untracked.len() <= MAX_UNTRACKED_FILES,
        "More than 10,000 untracked files; commit, ignore or remove some before handing off"
    );
    let untracked_tree = if untracked.is_empty() {
        None
    } else {
        let lfs = lfs_paths(&root, &untracked)?;
        untracked.retain(|path| {
            let lfs = lfs.contains(path);
            if lfs {
                left.push(LeftBehind {
                    path: path.clone(),
                    reason: LeftReason::LfsChange,
                    bytes: None,
                });
            }
            !lfs
        });
        let untracked_index = scratch.path().join("untracked-index");
        let mut input = Vec::new();
        for path in &untracked {
            input.extend_from_slice(path.as_bytes());
            input.push(0);
        }
        if untracked.is_empty() {
            None
        } else {
            git_stdin(
                &root,
                Some(&untracked_index),
                &["update-index", "--add", "-z", "--stdin"],
                &input,
            )?;
            Some(line(git_index(
                &root,
                &untracked_index,
                &["write-tree"],
                "record untracked files",
            )?)?)
        }
    };

    let commit = |tree: &str, parents: &[&str], message: &str| -> Result<String> {
        let mut args = vec!["commit-tree", tree];
        for parent in parents {
            args.extend(["-p", parent]);
        }
        args.extend(["-m", message]);
        line(git(&root, &args, "record the checkpoint")?)
    };
    let index_commit = commit(&index_tree, &[&head], "handoff index")?;
    let untracked_commit = untracked_tree
        .as_deref()
        .map(|tree| commit(tree, &[], "handoff untracked"))
        .transpose()?;
    let mut parents = vec![head.as_str(), index_commit.as_str()];
    if let Some(untracked) = &untracked_commit {
        parents.push(untracked);
    }
    let checkpoint = commit(&worktree_tree, &parents, "handoff")?;

    let (base, base_ref) = base(&root, branch.as_deref())?;
    let commits = match &base {
        Some(base) => line(git(
            &root,
            &["rev-list", "--count", &format!("{base}..{head}")],
            "count commits",
        )?)?
        .parse()
        .unwrap_or(0),
        None => line(git(
            &root,
            &["rev-list", "--count", &head],
            "count commits",
        )?)?
        .parse()
        .unwrap_or(0),
    };
    let diff_names = |from: &str, to: &str| -> Result<Vec<String>> {
        Ok(utf8_names(&git(
            &root,
            &["diff", "--name-only", "--no-renames", "-z", from, to, "--"],
            "list changes",
        )?))
    };
    let moved = Moved {
        commits,
        staged: diff_names(&head_tree, &index_tree)?,
        unstaged: diff_names(&index_tree, &worktree_tree)?,
        untracked: untracked.clone(),
    };
    let (ignored, ignored_more) = ignored(&root)?;
    left.extend(ignored);

    // A bundle names refs; give it one for exactly as long as it takes.
    let nonce: String = format!(
        "{:x}",
        Sha256::digest(scratch.path().to_string_lossy().as_bytes())
    )[..16]
        .to_owned();
    let bundle_ref = format!("refs/zuse/handoff/capture-{nonce}");
    git(
        &root,
        &["update-ref", &bundle_ref, &checkpoint],
        "record the checkpoint",
    )?;
    let bundle = scratch.path().join(BUNDLE);
    let bundled = {
        let mut args = vec![
            "bundle".to_owned(),
            "create".to_owned(),
            "--quiet".to_owned(),
            bundle.to_str().context("Invalid bundle path")?.to_owned(),
            bundle_ref.clone(),
        ];
        if let Some(base) = &base {
            args.push(format!("^{base}"));
        }
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        git(&root, &args, "bundle the history")
    };
    let _ = git(
        &root,
        &["update-ref", "-d", &bundle_ref],
        "remove a temporary ref",
    );
    bundled?;

    let manifest = Manifest {
        version: FORMAT,
        head,
        head_tree,
        worktree_tree,
        index_tree,
        branch,
        base,
        base_ref,
        checkpoint,
        bundle_ref,
        cwd: relative,
        source_root,
        intent_to_add,
        moved,
        left_behind: left,
        ignored_more,
        conversation,
        attachments: attachments.iter().map(|a| a.name.clone()).collect(),
    };

    let mut file = tempfile::NamedTempFile::new()?;
    {
        let mut archive = zip::ZipWriter::new(file.as_file_mut());
        let deflated = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .large_file(true)
            .unix_permissions(0o600);
        // Bundles are already compressed.
        let stored = deflated.compression_method(zip::CompressionMethod::Stored);
        archive.start_file(MANIFEST, deflated)?;
        archive.write_all(&serde_json::to_vec(&manifest)?)?;
        archive.start_file(BUNDLE, stored)?;
        ensure!(fs::metadata(&bundle)?.len() <= MAX_BYTES, "{TOO_LARGE}");
        std::io::copy(&mut fs::File::open(&bundle)?, &mut archive)?;
        for attachment in &attachments {
            archive.start_file(format!("{ATTACHMENTS}{}", attachment.name), deflated)?;
            archive.write_all(&attachment.bytes)?;
        }
        archive.finish()?;
    }
    let size_bytes = file.as_file().metadata()?.len();
    ensure!(size_bytes <= MAX_BYTES, "{TOO_LARGE}");
    let sha256 = sha256_file(file.as_file_mut())?;
    Ok(Checkpoint {
        file,
        sha256,
        size_bytes,
        manifest,
    })
}

/// An archive verified against its digest and expanded into a private folder.
pub struct Opened {
    pub manifest: Manifest,
    folder: tempfile::TempDir,
}

impl Opened {
    pub fn attachment(&self, name: &str) -> Result<Option<Vec<u8>>> {
        if !self.manifest.attachments.iter().any(|a| a == name) {
            return Ok(None);
        }
        Ok(Some(fs::read(
            self.folder.path().join("attachments").join(name),
        )?))
    }

    fn bundle(&self) -> PathBuf {
        self.folder.path().join(BUNDLE)
    }
}

/// Check the digest and the archive's shape, and expand it next to `scratch`.
pub fn open(archive: &Path, sha256: &str, scratch: &Path) -> Result<Opened> {
    let mut file = fs::File::open(archive)?;
    ensure!(file.metadata()?.len() <= MAX_BYTES, "{TOO_LARGE}");
    ensure!(
        sha256_file(&mut file)? == sha256,
        "Checkpoint integrity check failed"
    );
    fs::create_dir_all(scratch)?;
    let folder = tempfile::tempdir_in(scratch)?;
    let mut zip = zip::ZipArchive::new(file)?;
    ensure!(zip.len() <= MAX_ENTRIES, "Too many checkpoint entries");
    let mut seen = BTreeSet::new();
    let mut total = 0u64;
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index)?;
        let name = entry.name().to_owned();
        let relative = crate::path(&name)?;
        ensure!(
            !entry.is_dir()
                && seen.insert(name.clone())
                && (name == MANIFEST
                    || name == BUNDLE
                    || name
                        .strip_prefix(ATTACHMENTS)
                        .is_some_and(|n| !n.is_empty() && !n.contains('/'))),
            "Invalid checkpoint entry"
        );
        total = total
            .checked_add(entry.size())
            .context("Checkpoint is too large")?;
        ensure!(total <= MAX_BYTES, "Expanded checkpoint exceeds 200 MB");
        let target = folder.path().join(relative);
        fs::create_dir_all(target.parent().context("Invalid entry")?)?;
        let mut output = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)?;
        let copied = std::io::copy(&mut entry.by_ref().take(MAX_BYTES + 1), &mut output)?;
        ensure!(copied == entry.size(), "Invalid checkpoint entry size");
    }
    let manifest_file = folder.path().join(MANIFEST);
    ensure!(
        fs::metadata(&manifest_file).is_ok_and(|m| m.len() <= MAX_MANIFEST_BYTES),
        "Checkpoint manifest is missing"
    );
    let manifest: Manifest = serde_json::from_slice(&fs::read(manifest_file)?)?;
    ensure!(manifest.version == FORMAT, "Unsupported checkpoint format");
    ensure!(
        [
            &manifest.head,
            &manifest.checkpoint,
            &manifest.head_tree,
            &manifest.index_tree,
            &manifest.worktree_tree
        ]
        .iter()
        .all(|v| oid(v))
            && manifest.base.as_deref().is_none_or(oid),
        "Unsupported checkpoint manifest"
    );
    ensure!(
        manifest.bundle_ref.starts_with("refs/zuse/handoff/")
            && manifest
                .bundle_ref
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_')),
        "Unsupported checkpoint manifest"
    );
    if !manifest.cwd.is_empty() {
        crate::path(&manifest.cwd)?;
    }
    for path in manifest
        .intent_to_add
        .iter()
        .chain(&manifest.moved.untracked)
    {
        crate::path(path)?;
    }
    let mut expected: BTreeSet<String> = [MANIFEST.to_owned(), BUNDLE.to_owned()].into();
    for name in &manifest.attachments {
        ensure!(
            expected.insert(format!("{ATTACHMENTS}{name}")),
            "Duplicate checkpoint attachment"
        );
    }
    ensure!(
        seen == expected,
        "Checkpoint entries do not match the manifest"
    );
    Ok(Opened { manifest, folder })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restored {
    /// The branch checked out, or `None` for a detached HEAD. Differs from the
    /// manifest's branch when that name already held other commits here.
    pub branch: Option<String>,
    pub cwd: PathBuf,
}

fn branch_free(checkout: &Path, name: &str, head: &str) -> Result<bool> {
    let reference = format!("refs/heads/{name}");
    if !ref_exists(checkout, &reference) {
        return Ok(true);
    }
    let current = line(git(checkout, &["rev-parse", &reference], "read a branch")?)?;
    Ok(current == head)
}

/// Restore an opened checkpoint into `checkout`: a clean Git checkout of the
/// same repository holding `manifest.base` (fetched from the Git host by the
/// caller), such as a new worktree of the user's clone or a fresh clone.
/// A branch name that already holds other commits is never moved; the work
/// lands on a suffixed name instead.
pub fn restore(opened: &Opened, checkout: &Path) -> Result<Restored> {
    let manifest = &opened.manifest;
    let status = git(
        checkout,
        &["status", "--porcelain", "-z", "--untracked-files=all"],
        "read the destination",
    )?;
    ensure!(
        status.is_empty(),
        "The destination folder has changes of its own"
    );
    if let Some(base) = &manifest.base {
        ensure!(
            ref_exists(checkout, base),
            "The destination is missing the base commit {}; fetch it first",
            &base[..12.min(base.len())]
        );
    }
    let bundle = opened.bundle();
    let bundle = bundle.to_str().context("Invalid bundle path")?;
    git(
        checkout,
        &["bundle", "verify", "--quiet", bundle],
        "verify the checkpoint",
    )?;
    let received = format!("{RECEIVED_REF_PREFIX}{}", &manifest.checkpoint[..16]);
    git(
        checkout,
        &[
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-write-fetch-head",
            bundle,
            &format!("+{}:{received}", manifest.bundle_ref),
        ],
        "apply the checkpoint history",
    )?;
    let checkpoint = line(git(
        checkout,
        &["rev-parse", &received],
        "read the checkpoint",
    )?)?;
    ensure!(
        checkpoint == manifest.checkpoint,
        "Checkpoint history does not match its manifest"
    );
    let parents = line(git(
        checkout,
        &["rev-list", "--parents", "-n", "1", &checkpoint],
        "read the checkpoint",
    )?)?;
    let parents: Vec<&str> = parents.split_whitespace().skip(1).collect();
    ensure!(
        matches!(parents.len(), 2 | 3) && parents[0] == manifest.head,
        "Checkpoint history does not match its manifest"
    );
    let tree_of = |rev: &str| -> Result<String> {
        line(git(
            checkout,
            &["rev-parse", &format!("{rev}^{{tree}}")],
            "read the checkpoint",
        )?)
    };
    ensure!(
        tree_of(&checkpoint)? == manifest.worktree_tree
            && tree_of(parents[1])? == manifest.index_tree
            && tree_of(&manifest.head)? == manifest.head_tree,
        "Checkpoint trees do not match its manifest"
    );

    let branch = match &manifest.branch {
        Some(name) => {
            git(
                checkout,
                &["check-ref-format", "--branch", name],
                "check the branch name",
            )?;
            let mut chosen = None;
            for n in 1..=50 {
                let candidate = if n == 1 {
                    name.clone()
                } else if n == 2 {
                    format!("{name}-handoff")
                } else {
                    format!("{name}-handoff-{}", n - 1)
                };
                if !branch_free(checkout, &candidate, &manifest.head)? {
                    continue;
                }
                let exists = ref_exists(checkout, &format!("refs/heads/{candidate}"));
                let switched = if exists {
                    git(
                        checkout,
                        &["switch", "--quiet", &candidate],
                        "switch branch",
                    )
                } else {
                    git(
                        checkout,
                        &[
                            "switch",
                            "--quiet",
                            "--no-track",
                            "-c",
                            &candidate,
                            &manifest.head,
                        ],
                        "create the branch",
                    )
                };
                // A branch checked out in another worktree cannot be shared.
                if switched.is_ok() {
                    chosen = Some(candidate);
                    break;
                }
            }
            Some(chosen.context("Could not choose a branch name for the handoff")?)
        }
        None => {
            git(
                checkout,
                &["switch", "--quiet", "--detach", &manifest.head],
                "check out the checkpoint",
            )?;
            None
        }
    };
    // Worktree and index to W, then the index alone back to I.
    git(
        checkout,
        &["read-tree", "-m", "-u", "HEAD", &manifest.worktree_tree],
        "restore unstaged changes",
    )?;
    git(
        checkout,
        &["read-tree", &manifest.index_tree],
        "restore staged changes",
    )?;
    let _ = git(
        checkout,
        &["update-index", "-q", "--refresh"],
        "refresh the index",
    );
    if !manifest.intent_to_add.is_empty() {
        let mut args = vec!["add", "--intent-to-add", "--"];
        args.extend(manifest.intent_to_add.iter().map(String::as_str));
        git(checkout, &args, "restore intent-to-add files")?;
    }
    if let Some(untracked) = parents.get(2) {
        let scratch = tempfile::tempdir()?;
        let index = scratch.path().join("index");
        git_index(
            checkout,
            &index,
            &["read-tree", untracked],
            "read untracked files",
        )?;
        let listed = git_index(
            checkout,
            &index,
            &["ls-files", "-z"],
            "read untracked files",
        )?;
        for name in names(&listed) {
            let name = std::str::from_utf8(name)?;
            crate::path(name)?;
            let target = checkout.join(name);
            ensure!(
                fs::symlink_metadata(&target).is_err(),
                "Untracked file collides with a tracked file: {name}"
            );
        }
        git_index(
            checkout,
            &index,
            &["checkout-index", "--all"],
            "restore untracked files",
        )?;
    }
    let cwd = checkout.join(&manifest.cwd);
    fs::create_dir_all(&cwd)?;
    let checkout_root = fs::canonicalize(checkout)?;
    let cwd = fs::canonicalize(cwd)?;
    ensure!(
        cwd.starts_with(&checkout_root),
        "Task working directory escaped its checkout"
    );
    Ok(Restored { branch, cwd })
}

/// Group left-behind paths by reason for a short note.
pub fn left_behind_by_reason(manifest: &Manifest) -> BTreeMap<String, Vec<String>> {
    let mut grouped: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for entry in &manifest.left_behind {
        let reason = match entry.reason {
            LeftReason::Ignored => "ignored by .gitignore",
            LeftReason::LargeUntracked => "untracked and over 2 MB",
            LeftReason::OutsideLink => "link pointing outside the repository",
            LeftReason::NestedRepository => "nested Git repository",
            LeftReason::LfsChange => "changed Git LFS file",
            LeftReason::UnreadableName => "name is not UTF-8",
        };
        grouped
            .entry(reason.to_owned())
            .or_default()
            .push(entry.path.clone());
    }
    grouped
}

#[cfg(test)]
#[path = "v2_tests.rs"]
mod tests;
