//! Where a branch left the branch it is compared with.
use crate::EngineError;
use crate::git_workspace::text;
use std::path::Path;

/// The commit "Branch changes" start from: the newest one `head` shares with
/// `base`.
///
/// `base` is a branch by its short name, and a clone holds several copies of
/// it: its own and one per remote. Any of them can be out of date. Every
/// shared commit lies on `head`'s history, so the one closest to `head`
/// leaves out the most work that isn't this branch's.
///
/// `branch` is the one `head` is on. Compared with itself it would never show
/// anything, so then only the remotes' copies count: what isn't pushed yet.
pub(crate) async fn fork_point(
    root: &Path,
    base: &str,
    head: &str,
    branch: Option<&str>,
) -> Result<String, EngineError> {
    let mut closest: Option<(u64, String)> = None;
    for copy in copies(root, base, branch).await {
        let Ok(shared) = text(root, &["merge-base", "--", &copy, head]).await else {
            continue;
        };
        let since = format!("{shared}..{head}");
        let distance = text(root, &["rev-list", "--count", &since, "--"]).await?;
        let distance = distance.parse().unwrap_or(u64::MAX);
        if closest.as_ref().is_none_or(|(least, _)| distance < *least) {
            closest = Some((distance, shared));
        }
    }
    closest
        .map(|(_, shared)| shared)
        .ok_or_else(|| EngineError::Other(format!("no merge base with {base}")))
}

/// Every ref that holds `base`, or `base` itself when it isn't a branch.
async fn copies(root: &Path, base: &str, branch: Option<&str>) -> Vec<String> {
    let local = format!("refs/heads/{base}");
    let remote = format!("refs/remotes/*/{base}");
    let found = text(
        root,
        &["for-each-ref", "--format=%(refname)", &local, &remote],
    )
    .await
    .unwrap_or_default();
    // Git also lists the branches below `base/`, which are other branches.
    let below = format!("{local}/");
    let found: Vec<String> = found
        .lines()
        .filter(|name| !name.starts_with(&below))
        .map(str::to_owned)
        .collect();
    let elsewhere: Vec<String> = match branch {
        Some(branch) if branch == base => found.iter().filter(|r| **r != local).cloned().collect(),
        _ => Vec::new(),
    };
    if !elsewhere.is_empty() {
        elsewhere
    } else if found.is_empty() {
        vec![base.to_owned()]
    } else {
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(root: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .current_dir(root)
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    fn commit(root: &Path, subject: &str) -> String {
        git(root, &["commit", "-q", "--allow-empty", "-m", subject]);
        git(root, &["rev-parse", "HEAD"])
    }

    /// A repository on `main` with one commit, which it returns.
    fn repository() -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q", "-b", "main"]);
        let first = commit(dir.path(), "first");
        (dir, first)
    }

    fn remote_main(root: &Path, sha: &str) {
        git(root, &["update-ref", "refs/remotes/origin/main", sha]);
    }

    #[tokio::test]
    async fn an_old_copy_of_the_base_does_not_add_other_peoples_work() {
        let (dir, _old) = repository();
        let root = dir.path();
        git(root, &["checkout", "-q", "-b", "feature"]);
        let newer = commit(root, "somebody else's work on main");
        remote_main(root, &newer);
        commit(root, "mine");
        let start = fork_point(root, "main", "HEAD", Some("feature")).await;
        assert_eq!(start.unwrap(), newer);
    }

    #[tokio::test]
    async fn a_base_that_is_ahead_of_its_remote_counts() {
        let (dir, first) = repository();
        let root = dir.path();
        remote_main(root, &first);
        let local = commit(root, "on main, not pushed");
        git(root, &["checkout", "-q", "-b", "feature"]);
        commit(root, "mine");
        let start = fork_point(root, "main", "HEAD", Some("feature")).await;
        assert_eq!(start.unwrap(), local);
    }

    #[tokio::test]
    async fn on_the_base_itself_only_what_is_not_pushed_is_new() {
        let (dir, first) = repository();
        let root = dir.path();
        remote_main(root, &first);
        commit(root, "on main, not pushed");
        let start = fork_point(root, "main", "HEAD", Some("main")).await;
        assert_eq!(start.unwrap(), first);
    }

    #[tokio::test]
    async fn on_the_base_without_a_remote_only_the_working_tree_is_new() {
        let (dir, first) = repository();
        let start = fork_point(dir.path(), "main", "HEAD", Some("main")).await;
        assert_eq!(start.unwrap(), first);
    }

    #[tokio::test]
    async fn a_base_that_only_the_remote_has_works() {
        let (dir, first) = repository();
        let root = dir.path();
        git(root, &["update-ref", "refs/remotes/origin/release", &first]);
        commit(root, "mine");
        let start = fork_point(root, "release", "HEAD", Some("main")).await;
        assert_eq!(start.unwrap(), first);
        assert!(fork_point(root, "missing", "HEAD", None).await.is_err());
    }

    #[tokio::test]
    async fn a_branch_named_below_the_base_is_not_the_base() {
        let (dir, first) = repository();
        let root = dir.path();
        git(root, &["update-ref", "refs/remotes/origin/release", &first]);
        git(root, &["checkout", "-q", "-b", "release/wip"]);
        commit(root, "mine");
        let start = fork_point(root, "release", "HEAD", Some("release/wip")).await;
        assert_eq!(start.unwrap(), first);
    }
}
