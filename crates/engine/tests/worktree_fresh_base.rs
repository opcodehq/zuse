//! New worktrees start from the remote's latest commits: the base is fetched
//! first, `HEAD` means the remote's default branch, unpushed local commits
//! on top of the remote win, a diverged local default branch loses to the
//! remote. A failed remote refresh prevents creation; deliberate local bases
//! remain available without network access.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use zuse_protocol::WorktreeProgress;

fn git(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "test@test")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "test@test")
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn commit(repo: &Path, message: &str) -> String {
    git(repo, &["commit", "--allow-empty", "-q", "-m", message]);
    git(repo, &["rev-parse", "HEAD"])
}

struct Fixture {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    remote: PathBuf,
    repo: PathBuf,
    upstream: PathBuf,
    repos: zuse_engine::Repos,
}

/// A bare `remote`, the user's `repo` clone, and an `upstream` clone that
/// lands commits on the remote behind the user's back.
fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    let remote = root.join("remote.git");
    let seed = root.join("seed");
    std::fs::create_dir_all(&seed).unwrap();
    git(&seed, &["init", "-q", "-b", "main"]);
    commit(&seed, "initial");
    git(&root, &["clone", "-q", "--bare", "seed", "remote.git"]);
    git(&root, &["clone", "-q", "remote.git", "repo"]);
    git(&root, &["clone", "-q", "remote.git", "upstream"]);
    let repos = zuse_engine::Repos::with_worktrees_root(
        &root.join("settings"),
        "test-device",
        root.join("worktrees"),
    );
    Fixture {
        repo: root.join("repo"),
        upstream: root.join("upstream"),
        remote,
        root,
        repos,
        _tmp: tmp,
    }
}

impl Fixture {
    fn push_upstream(&self, message: &str) -> String {
        let sha = commit(&self.upstream, message);
        git(&self.upstream, &["push", "-q", "origin", "HEAD"]);
        sha
    }

    async fn create(&self, base: &str) -> (String, Vec<WorktreeProgress>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        let worktree = self
            .repos
            .create_worktree_with_progress(&self.repo, base, move |progress| {
                sink.lock().unwrap().push(progress)
            })
            .await
            .unwrap();
        let path = PathBuf::from(&worktree.path);
        // `remote` and `merge` are what tracking is; Zuse's own mark is not.
        let config = git(&path, &["config", "--get-regexp", "^branch\\."]);
        for key in ["remote", "merge"] {
            assert!(
                !config.contains(&format!("branch.{}.{key} ", worktree.branch)),
                "the fresh branch must not track the base's upstream"
            );
        }
        let head = git(&path, &["rev-parse", "HEAD"]);
        (head, seen.lock().unwrap().clone())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn unpushed_local_commits_win_over_the_remote() {
    let f = fixture();
    let local = commit(&f.repo, "unpushed local work");

    let (head, _) = f.create("main").await;

    assert_eq!(head, local);
}

#[tokio::test(flavor = "multi_thread")]
async fn diverged_feature_branch_keeps_the_local_commits() {
    let f = fixture();
    git(&f.upstream, &["checkout", "-q", "-b", "feature"]);
    f.push_upstream("feature on the remote");
    git(&f.repo, &["fetch", "-q", "origin"]);
    git(
        &f.repo,
        &[
            "checkout",
            "-q",
            "-b",
            "feature",
            "--track",
            "origin/feature",
        ],
    );
    // A local rewrite (rebase/amend) not force-pushed yet...
    git(&f.repo, &["reset", "-q", "--hard", "main"]);
    let local = commit(&f.repo, "rebased feature");
    // ...while the remote branch also moves.
    f.push_upstream("more remote feature work");
    git(&f.repo, &["checkout", "-q", "main"]);

    let (head, _) = f.create("feature").await;

    assert_eq!(head, local);
}

#[tokio::test(flavor = "multi_thread")]
async fn option_shaped_base_is_never_fetched() {
    let f = fixture();
    let marker = f.root.join("injected");
    let base = format!("origin/--upload-pack=touch {}", marker.display());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = seen.clone();

    let result = f
        .repos
        .create_worktree_with_progress(&f.repo, &base, move |progress| {
            sink.lock().unwrap().push(progress)
        })
        .await;

    assert!(result.is_err());
    assert!(!marker.exists());
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .all(|progress| !matches!(progress, WorktreeProgress::Fetching { .. }))
    );
}
