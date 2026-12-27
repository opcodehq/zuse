//! Rebasing pull request branches without touching anyone's checkout: the work
//! happens in a detached scratch worktree, and a branch only moves once its
//! rebase is finished and pushed with a lease on the commit it was read at.
use crate::{
    EngineError,
    git_workspace::{git, text},
};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

pub(super) enum Rebased {
    Head(String),
    Conflict(Vec<String>),
}

/// Why a branch must not be rewritten right now.
pub(super) enum Blocked {
    /// Its checkout has work that isn't on GitHub.
    Unpushed,
}

/// Why a push didn't go through.
pub(super) enum Refused {
    /// The branch isn't at the commit it was read at.
    Moved(EngineError),
    /// GitHub won't take it, and wouldn't later either.
    Rejected(EngineError),
    Failed(EngineError),
}

impl Refused {
    pub fn into_error(self) -> EngineError {
        match self {
            Self::Moved(error) | Self::Rejected(error) | Self::Failed(error) => error,
        }
    }
}

pub(super) struct Repository {
    pub root: PathBuf,
    pub remote: String,
    /// Where fetched commits are kept while this runs.
    refs: String,
    scratch: PathBuf,
}

impl Repository {
    pub fn new(root: PathBuf, remote: String, scratch: PathBuf) -> Self {
        let refs = format!("refs/zuse/restack/{}", crate::new_id());
        Self {
            root,
            remote,
            refs,
            scratch,
        }
    }

    /// Fetch remote refs and return the commit each is at.
    pub async fn fetch(&self, sources: &[String]) -> Result<Vec<String>, EngineError> {
        let specs: Vec<String> = sources
            .iter()
            .enumerate()
            .map(|(ix, source)| format!("+{source}:{}/{ix}", self.refs))
            .collect();
        let mut args = vec!["fetch", "--no-tags", "--no-write-fetch-head", &self.remote];
        args.extend(specs.iter().map(String::as_str));
        git(&self.root, &args, &[]).await?;
        let mut heads = Vec::new();
        for ix in 0..sources.len() {
            let name = format!("{}/{ix}^{{commit}}", self.refs);
            heads.push(text(&self.root, &["rev-parse", "--verify", &name]).await?);
        }
        Ok(heads)
    }

    pub async fn contains(&self, head: &str, commit: &str) -> bool {
        git(
            &self.root,
            &["merge-base", "--is-ancestor", commit, head],
            &[],
        )
        .await
        .is_ok()
    }

    pub async fn merge_base(&self, a: &str, b: &str) -> Option<String> {
        text(&self.root, &["merge-base", a, b]).await.ok()
    }

    /// Replay `old_base..head` onto `onto`.
    pub async fn rebase(
        &self,
        onto: &str,
        old_base: &str,
        head: &str,
    ) -> Result<Rebased, EngineError> {
        self.remove_scratch().await;
        if let Some(parent) = self.scratch.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let path = self.scratch.to_string_lossy().into_owned();
        // A scratch checkout has no installed dependencies for hooks to use.
        let hooks = format!("core.hooksPath={path}/.no-hooks");
        git(
            &self.root,
            &["-c", &hooks, "worktree", "add", "--detach", &path, head],
            &[],
        )
        .await?;
        // Stands for `onto` with `old_base` in it, so what the branch merged in
        // from either is not replayed as its own.
        let base = self
            .commit(&format!("{onto}^{{tree}}"), &[onto, old_base], "Base")
            .await?;
        let done = git(
            &self.scratch,
            &[
                "-c",
                &hooks,
                "-c",
                "rebase.autoStash=false",
                "-c",
                "rebase.rebaseMerges=false",
                "rebase",
                "--no-update-refs",
                "--reapply-cherry-picks",
                "--onto",
                onto,
                &base,
            ],
            &[],
        )
        .await;
        let result = match done {
            Ok(_) => self.keep_merged_changes(&hooks, &base, head).await,
            Err(error) => self.conflict(error).await,
        };
        self.remove_scratch().await;
        result
    }

    /// The files Git stopped at, or `error` when it stopped for another reason.
    async fn conflict(&self, error: EngineError) -> Result<Rebased, EngineError> {
        let files = text(&self.scratch, &["diff", "--name-only", "--diff-filter=U"])
            .await
            .unwrap_or_default();
        if files.is_empty() {
            return Err(error);
        }
        Ok(Rebased::Conflict(
            files.lines().map(str::to_owned).collect(),
        ))
    }

    /// A rebase replays no merge commits, and with them loses what was changed
    /// there, like a resolved conflict. Merge `head` into `base` to see what it
    /// should have come to, and commit what is missing.
    async fn keep_merged_changes(
        &self,
        hooks: &str,
        base: &str,
        head: &str,
    ) -> Result<Rebased, EngineError> {
        let scratch = &self.scratch;
        let rebased = text(scratch, &["rev-parse", "HEAD"]).await?;
        let range = format!("{base}..{head}");
        if text(
            &self.root,
            &["rev-list", "--merges", "--max-count=1", &range],
        )
        .await?
        .is_empty()
        {
            return Ok(Rebased::Head(rebased));
        }
        git(
            scratch,
            &["-c", hooks, "checkout", "--quiet", "--detach", base],
            &[],
        )
        .await?;
        let merge = ["-c", hooks, "merge", "--no-commit", "--no-ff", head];
        if let Err(error) = git(scratch, &merge, &[]).await {
            return self.conflict(error).await;
        }
        let tree = text(scratch, &["write-tree"]).await?;
        let replayed = text(scratch, &["rev-parse", &format!("{rebased}^{{tree}}")]).await?;
        Ok(Rebased::Head(if tree == replayed {
            rebased
        } else {
            let message = "Keep the changes made in merge commits";
            self.commit(&tree, &[&rebased], message).await?
        }))
    }

    async fn commit(
        &self,
        tree: &str,
        parents: &[&str],
        message: &str,
    ) -> Result<String, EngineError> {
        let mut args = vec!["commit-tree", tree, "-m", message];
        args.extend(parents.iter().flat_map(|parent| ["-p", *parent]));
        text(&self.root, &args).await
    }

    /// Whether the remote answers.
    pub async fn reachable(&self) -> bool {
        git(
            &self.root,
            &["ls-remote", "--quiet", &self.remote, "HEAD"],
            &[],
        )
        .await
        .is_ok()
    }

    async fn remove_scratch(&self) {
        let path = self.scratch.to_string_lossy().into_owned();
        if self.scratch.exists() {
            let _ = git(&self.root, &["worktree", "remove", "--force", &path], &[]).await;
            let _ = std::fs::remove_dir_all(&self.scratch);
        }
        let _ = git(&self.root, &["worktree", "prune"], &[]).await;
    }

    /// Move the remote branch from `old` to `new`, or fail if it has moved.
    pub async fn push(&self, branch: &str, old: &str, new: &str) -> Result<(), Refused> {
        let lease = format!("--force-with-lease=refs/heads/{branch}:{old}");
        let spec = format!("{new}:refs/heads/{branch}");
        git(
            &self.root,
            // Only this branch, whatever this checkout pushes along otherwise.
            &[
                "push",
                "--no-verify",
                "--no-follow-tags",
                "--recurse-submodules=no",
                &lease,
                &self.remote,
                &spec,
            ],
            &[],
        )
        .await
        .map(|_| ())
        .map_err(|error| {
            let text = error.to_string();
            if text.contains("(stale info)") || text.contains("cannot lock ref") {
                Refused::Moved(error)
            } else if text.contains("rejected]") {
                Refused::Rejected(error)
            } else {
                Refused::Failed(error)
            }
        })
    }

    /// The worktree that has `branch` checked out.
    async fn owner(&self, branch: &str) -> Option<PathBuf> {
        let list = text(&self.root, &["worktree", "list", "--porcelain"])
            .await
            .ok()?;
        let wanted = format!("branch refs/heads/{branch}");
        list.split("\n\n")
            .find(|entry| entry.lines().any(|line| line == wanted))
            .and_then(|entry| entry.lines().next()?.strip_prefix("worktree "))
            .map(PathBuf::from)
    }

    /// The commit the local branch is at, if there is one.
    async fn local(&self, branch: &str) -> Option<String> {
        let local = format!("refs/heads/{branch}");
        text(&self.root, &["rev-parse", "--verify", "--quiet", &local])
            .await
            .ok()
    }

    /// Local work on `branch` must all be on GitHub before it is rewritten: in
    /// `head`, or in a commit it `was` at before a rewrite the local branch
    /// hasn't followed yet. Returns the commit the local branch is at.
    pub async fn check_owner(
        &self,
        branch: &str,
        head: &str,
        was: &[String],
    ) -> Result<Option<String>, Blocked> {
        let Some(mut local) = self.local(branch).await else {
            return Ok(None);
        };
        if !self.contains(head, &local).await {
            let mut pushed = false;
            for was in was {
                pushed |= self.contains(was, &local).await;
            }
            if !pushed {
                return Err(Blocked::Unpushed);
            }
            if self.finish_move(branch, &local, head).await {
                local = head.to_owned();
            }
        }
        let settled = match self.owner(branch).await {
            Some(owner) => text(&owner, &["status", "--porcelain", "--untracked-files=no"])
                .await
                .is_ok_and(|changes| changes.is_empty()),
            // Git won't move a branch, not even to where it is, while a
            // worktree is halfway through rebasing it.
            None => git(
                &self.root,
                &["branch", "--force", "--no-track", branch, &local],
                &[],
            )
            .await
            .is_ok(),
        };
        if !settled {
            return Err(Blocked::Unpushed);
        }
        Ok(Some(local))
    }

    /// Move `branch` as well when [`move_checkout`] was stopped after its files
    /// had moved: exactly what `new` has is then staged on `seen`.
    async fn finish_move(&self, branch: &str, seen: &str, new: &str) -> bool {
        let Some(owner) = self.owner(branch).await else {
            return false;
        };
        let staged = ["diff-index", "--cached", "--quiet", new, "--"];
        let name = format!("refs/heads/{branch}");
        let ahead = ["update-ref", "-m", "restack", &name, new, seen];
        git(&owner, &staged, &[]).await.is_ok() && git(&owner, &ahead, &[]).await.is_ok()
    }

    /// Bring the local branch from `seen`, where [`Self::check_owner`] found
    /// it, to `new`, in its worktree when it has one. Work done here since
    /// stays: a commit moved the branch, and Git keeps an edit.
    pub async fn follow(
        &self,
        branch: &str,
        seen: Option<&str>,
        new: &str,
    ) -> Result<(), EngineError> {
        let local = self.local(branch).await;
        if local.as_deref() != seen {
            return Err(newer_work());
        }
        let Some(local) = local.filter(|local| local != new) else {
            return Ok(());
        };
        if let Some(owner) = self.owner(branch).await {
            return move_checkout(&owner, branch, &local, new).await;
        }
        let name = format!("refs/heads/{branch}");
        git(&self.root, &["update-ref", &name, new, &local], &[])
            .await
            .map(|_| ())
    }

    pub async fn finish(&self) {
        self.remove_scratch().await;
        let refs = text(
            &self.root,
            &["for-each-ref", "--format=%(refname)", &self.refs],
        )
        .await
        .unwrap_or_default();
        for name in refs.lines() {
            let _ = git(&self.root, &["update-ref", "-d", name], &[]).await;
        }
    }
}

fn newer_work() -> EngineError {
    EngineError::Other("it has newer work.".into())
}

/// Move `branch`, checked out at `owner`, from `seen` to `new` with its files.
/// Git holds the branch at `seen` meanwhile: nobody can commit to it or leave
/// it halfway, and unless this ends with `commit` it stays where it was.
pub(super) async fn move_checkout(
    owner: &Path,
    branch: &str,
    seen: &str,
    new: &str,
) -> Result<(), EngineError> {
    // A file only saved again, unchanged, would count as an edit in the way.
    // This fails when there are real edits, which are looked at below.
    let _ = git(owner, &["update-index", "-q", "--refresh"], &[]).await;
    let mut hold = tokio::process::Command::new("git")
        .args(["update-ref", "-m", "restack", "--stdin"])
        .current_dir(owner)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut input = hold.stdin.take().expect("it is piped");
    let mut answers = BufReader::new(hold.stdout.take().expect("it is piped")).lines();
    let moved = async {
        let ask = format!("start\nupdate HEAD {new} {seen}\nprepare\n");
        input.write_all(ask.as_bytes()).await?;
        while answers.next_line().await?.ok_or_else(newer_work)? != "prepare: ok" {}
        let on = text(owner, &["symbolic-ref", "HEAD"]).await?;
        if on != format!("refs/heads/{branch}") {
            return Err(newer_work());
        }
        // Keeps what is edited here, or changes nothing when it can't.
        git(owner, &["read-tree", "-m", "-u", seen, new], &[]).await?;
        Ok(input.write_all(b"commit\n").await?)
    }
    .await;
    drop(input);
    let done = hold.wait().await?;
    moved?;
    if !done.success() {
        git(owner, &["read-tree", "-m", "-u", new, seen], &[]).await?;
        return Err(EngineError::Other("Git couldn't move the branch.".into()));
    }
    Ok(())
}
