//! Rebasing pull request branches without touching anyone's checkout: the work
//! happens in a detached scratch worktree, and a branch only moves once its
//! rebase is finished and pushed with a lease on the commit it was read at.
use crate::{
    EngineError,
    git_workspace::{git, text},
};
use std::path::PathBuf;

pub(super) enum Rebased {
    Head(String),
    Conflict(Vec<String>),
}

/// Why a branch must not be rewritten right now.
pub(super) enum Blocked {
    /// Its checkout has work that isn't on GitHub.
    Unpushed,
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
        let done = git(
            &self.scratch,
            &[
                "-c",
                &hooks,
                "-c",
                "rebase.autoStash=false",
                "rebase",
                "--no-update-refs",
                "--onto",
                onto,
                old_base,
            ],
            &[],
        )
        .await;
        let result = match done {
            Ok(_) => text(&self.scratch, &["rev-parse", "HEAD"])
                .await
                .map(Rebased::Head),
            Err(error) => {
                let files = text(&self.scratch, &["diff", "--name-only", "--diff-filter=U"])
                    .await
                    .unwrap_or_default();
                let _ = git(&self.scratch, &["rebase", "--abort"], &[]).await;
                if files.is_empty() {
                    Err(error)
                } else {
                    Ok(Rebased::Conflict(
                        files.lines().map(str::to_owned).collect(),
                    ))
                }
            }
        };
        self.remove_scratch().await;
        result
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
    pub async fn push(&self, branch: &str, old: &str, new: &str) -> Result<(), EngineError> {
        let lease = format!("--force-with-lease=refs/heads/{branch}:{old}");
        let spec = format!("{new}:refs/heads/{branch}");
        git(
            &self.root,
            &["push", "--no-verify", &lease, &self.remote, &spec],
            &[],
        )
        .await
        .map(|_| ())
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

    /// Local work on `branch` must all be on GitHub before it is rewritten: in
    /// `head`, or in a commit it `was` at before a rewrite the local branch
    /// hasn't followed yet.
    pub async fn check_owner(
        &self,
        branch: &str,
        head: &str,
        was: &[String],
    ) -> Result<(), Blocked> {
        let local = format!("refs/heads/{branch}");
        if let Ok(local) = text(&self.root, &["rev-parse", "--verify", "--quiet", &local]).await
            && !self.contains(head, &local).await
        {
            let mut pushed = false;
            for was in was {
                pushed |= self.contains(was, &local).await;
            }
            if !pushed {
                return Err(Blocked::Unpushed);
            }
        }
        if let Some(owner) = self.owner(branch).await
            && text(&owner, &["status", "--porcelain", "--untracked-files=no"])
                .await
                .is_ok_and(|changes| !changes.is_empty())
        {
            return Err(Blocked::Unpushed);
        }
        Ok(())
    }

    /// Bring the local branch to `new`, in its worktree when it has one. Git
    /// refuses rather than lose an edit made since [`Self::check_owner`].
    pub async fn follow(&self, branch: &str, new: &str) -> Result<(), EngineError> {
        if let Some(owner) = self.owner(branch).await {
            return git(&owner, &["reset", "--keep", new], &[])
                .await
                .map(|_| ());
        }
        let local = format!("refs/heads/{branch}");
        if let Ok(old) = text(&self.root, &["rev-parse", "--verify", "--quiet", &local]).await {
            git(&self.root, &["update-ref", &local, new, &old], &[]).await?;
        }
        Ok(())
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
