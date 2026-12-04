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
        assert!(
            git(&path, &["config", "--get-regexp", "^branch\\."])
                .lines()
                .all(|line| !line.starts_with(&format!("branch.{}.", worktree.branch))),
            "the fresh branch must not track the base's upstream"
        );
        let head = git(&path, &["rev-parse", "HEAD"]);
        (head, seen.lock().unwrap().clone())
    }
}

fn phases(branch: &str, offline: bool) -> Vec<WorktreeProgress> {
    vec![
        WorktreeProgress::Fetching {
            branch: branch.into(),
        },
        WorktreeProgress::Creating {
            branch: branch.into(),
            offline,
        },
    ]
}

#[tokio::test(flavor = "multi_thread")]
async fn head_base_starts_from_the_fetched_default_branch() {
    let f = fixture();
    let local_main = git(&f.repo, &["rev-parse", "main"]);
    // The main checkout sits on an older feature branch.
    git(&f.repo, &["checkout", "-q", "-b", "feature"]);
    commit(&f.repo, "feature work");
    let latest = f.push_upstream("landed upstream");

    let (head, progress) = f.create("HEAD").await;

    assert_eq!(head, latest);
    assert_eq!(progress, phases("main", false));
    // Only the remote-tracking ref moves; the user's local main is untouched.
    assert_eq!(git(&f.repo, &["rev-parse", "main"]), local_main);
}

#[tokio::test(flavor = "multi_thread")]
async fn named_branch_behind_its_remote_uses_the_remote_commit() {
    let f = fixture();
    let latest = f.push_upstream("landed upstream");

    let (head, progress) = f.create("main").await;

    assert_eq!(head, latest);
    assert_eq!(progress, phases("main", false));
}

#[tokio::test(flavor = "multi_thread")]
async fn unpushed_local_commits_win_over_the_remote() {
    let f = fixture();
    let local = commit(&f.repo, "unpushed local work");

    let (head, _) = f.create("main").await;

    assert_eq!(head, local);
}

#[tokio::test(flavor = "multi_thread")]
async fn implicit_default_uses_the_remote_even_when_local_main_is_ahead() {
    let f = fixture();
    let remote = git(&f.repo, &["rev-parse", "origin/main"]);
    let local = commit(&f.repo, "unpushed local main");

    let (head, progress) = f.create("HEAD").await;

    assert_eq!(head, remote);
    assert_eq!(progress, phases("main", false));
    assert_eq!(git(&f.repo, &["rev-parse", "main"]), local);
}

#[tokio::test(flavor = "multi_thread")]
async fn diverged_default_branch_uses_the_remote_commit() {
    let f = fixture();
    // Local main picked up commits the remote never got (e.g. the remote's
    // history was rewritten after this clone) while the remote moved on.
    commit(&f.repo, "stale local-only commit");
    let latest = f.push_upstream("landed upstream");

    let (head, progress) = f.create("main").await;
    assert_eq!(head, latest);
    assert_eq!(progress, phases("main", false));

    let (head, _) = f.create("HEAD").await;
    assert_eq!(head, latest);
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
async fn unreachable_remote_prevents_creation() {
    let f = fixture();
    std::fs::remove_dir_all(&f.remote).unwrap();
    assert_refresh_failure(&f, "HEAD", "origin/main").await;
}

async fn assert_refresh_failure(f: &Fixture, base: &str, expected: &str) {
    let before = git(&f.repo, &["worktree", "list", "--porcelain"]);
    let branches = git(&f.repo, &["for-each-ref", "refs/heads"]);
    let seen = Mutex::new(Vec::new());
    let error = f
        .repos
        .create_worktree_with_progress(&f.repo, base, |phase| {
            seen.lock().unwrap().push(phase);
        })
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains(expected), "{error}");
    assert!(error.contains("Check remote access"), "{error}");
    assert!(error.contains("No worktree was created"), "{error}");
    assert_eq!(git(&f.repo, &["worktree", "list", "--porcelain"]), before);
    assert_eq!(git(&f.repo, &["for-each-ref", "refs/heads"]), branches);
    assert!(!f.root.join("worktrees").exists());
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .all(|phase| !matches!(phase, WorktreeProgress::Creating { .. }))
    );
    assert!(git(&f.repo, &["for-each-ref", "refs/zuse/worktree-bases"]).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn deleted_remote_feature_prevents_creation_but_implicit_default_works() {
    let f = fixture();
    git(&f.repo, &["checkout", "-q", "-b", "feature"]);
    commit(&f.repo, "feature work");
    git(&f.repo, &["push", "-q", "-u", "origin", "feature"]);
    git(
        &f.upstream,
        &["push", "-q", "origin", "--delete", "feature"],
    );
    assert_refresh_failure(&f, "feature", "origin/feature").await;
    let latest = f.push_upstream("new default commit");
    assert_eq!(f.create("HEAD").await.0, latest);
}

#[tokio::test(flavor = "multi_thread")]
async fn explicit_feature_tag_commit_and_local_tracking_preserve_the_pick() {
    let f = fixture();
    git(&f.repo, &["checkout", "-q", "-b", "feature"]);
    let feature = commit(&f.repo, "feature work");
    git(&f.repo, &["push", "-q", "-u", "origin", "feature"]);
    git(&f.repo, &["tag", "snapshot"]);
    let latest = f.push_upstream("new default commit");
    assert_eq!(f.create("HEAD").await.0, latest);
    assert_eq!(f.create("feature").await.0, feature);
    std::fs::remove_dir_all(&f.remote).unwrap();
    assert_eq!(f.create("snapshot").await.0, feature);
    assert_eq!(f.create(&feature).await.0, feature);
    assert_eq!(f.create("feature~0").await.0, feature);
    git(&f.repo, &["checkout", "-q", "-b", "local-only"]);
    let local = commit(&f.repo, "local only");
    assert_eq!(f.create("local-only").await.0, local);
    git(&f.repo, &["config", "branch.feature.remote", "."]);
    git(
        &f.repo,
        &["config", "branch.feature.merge", "refs/heads/local-only"],
    );
    assert_eq!(f.create("feature").await.0, feature);
}

#[tokio::test(flavor = "multi_thread")]
async fn explicit_remote_revision_expressions_remain_available_offline() {
    let f = fixture();
    let initial = git(&f.repo, &["rev-parse", "main"]);
    let latest = f.push_upstream("new main");
    git(&f.repo, &["fetch", "-q", "origin"]);
    std::fs::remove_dir_all(&f.remote).unwrap();

    for base in ["origin/main~1", "refs/remotes/origin/main^1"] {
        assert_eq!(f.create(base).await.0, initial);
    }
    assert_eq!(f.create("origin/main^{commit}").await.0, latest);
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_qualified_base_ignores_same_named_local_branches() {
    let f = fixture();
    let local = commit(&f.repo, "unpushed main");
    git(&f.repo, &["branch", "origin/main", &local]);
    let latest = f.push_upstream("landed upstream");
    for base in ["origin/main", "refs/remotes/origin/main"] {
        assert_eq!(f.create(base).await.0, latest);
    }
    assert_eq!(git(&f.repo, &["rev-parse", "refs/heads/main"]), local);
}

#[tokio::test(flavor = "multi_thread")]
async fn fetched_commit_does_not_depend_on_tracking_mapping_or_fetch_head() {
    let f = fixture();
    git(&f.upstream, &["checkout", "-q", "-b", "feature"]);
    f.push_upstream("initial feature");
    git(&f.repo, &["fetch", "-q", "origin"]);
    git(&f.repo, &["branch", "--track", "topic", "origin/feature"]);
    // A narrow mapping excludes feature; the local branch's merge source also
    // differs from its name. Neither tracking refs nor FETCH_HEAD are reliable.
    git(
        &f.repo,
        &[
            "config",
            "remote.origin.fetch",
            "+refs/heads/main:refs/remotes/origin/main",
        ],
    );
    let stale = git(&f.repo, &["rev-parse", "refs/remotes/origin/feature"]);
    let fetch_head = f.repo.join(".git/FETCH_HEAD");
    std::fs::write(&fetch_head, "sentinel\n").unwrap();
    let latest = f.push_upstream("latest feature");
    assert_eq!(f.create("topic").await.0, latest);
    assert_eq!(f.create("origin/feature").await.0, latest);
    assert_eq!(f.create("feature").await.0, latest);
    assert_eq!(std::fs::read_to_string(fetch_head).unwrap(), "sentinel\n");
    assert_eq!(
        git(&f.repo, &["rev-parse", "refs/remotes/origin/feature"]),
        stale
    );
    assert!(git(&f.repo, &["for-each-ref", "refs/zuse/worktree-bases"]).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_or_stale_remote_head_uses_the_actual_default_in_picker_order_and_creation() {
    let f = fixture();
    git(&f.repo, &["checkout", "-q", "-b", "feature"]);
    commit(&f.repo, "feature work");
    let latest = f.push_upstream("new main");
    git(
        &f.repo,
        &["symbolic-ref", "--delete", "refs/remotes/origin/HEAD"],
    );
    assert_eq!(f.create("HEAD").await.0, latest);
    assert_eq!(f.repos.branches(&f.repo).await.unwrap()[0], "main");
    git(
        &f.repo,
        &["update-ref", "refs/remotes/origin/deleted", &latest],
    );
    git(
        &f.repo,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/deleted",
        ],
    );
    assert_eq!(f.create("HEAD").await.0, latest);
    assert_eq!(f.repos.branches(&f.repo).await.unwrap()[0], "main");
}

#[tokio::test(flavor = "multi_thread")]
async fn discovered_default_can_be_explicitly_selected_without_a_tracking_ref() {
    let f = fixture();
    git(
        &f.repo,
        &[
            "config",
            "remote.origin.fetch",
            "+refs/heads/main:refs/remotes/origin/main",
        ],
    );
    git(&f.upstream, &["checkout", "-q", "-b", "trunk"]);
    let latest = f.push_upstream("new default");
    git(&f.remote, &["symbolic-ref", "HEAD", "refs/heads/trunk"]);

    assert_eq!(f.create("HEAD").await.0, latest);
    assert_eq!(f.repos.branches(&f.repo).await.unwrap()[0], "trunk");
    let tracking = Command::new("git")
        .args([
            "show-ref",
            "--verify",
            "--quiet",
            "refs/remotes/origin/trunk",
        ])
        .current_dir(&f.repo)
        .status()
        .unwrap();
    assert!(!tracking.success());
    assert_eq!(f.create("trunk").await.0, latest);
}

#[tokio::test(flavor = "multi_thread")]
async fn repository_without_remotes_skips_the_fetch() {
    let f = fixture();
    let solo = f.root.join("solo");
    std::fs::create_dir_all(&solo).unwrap();
    git(&solo, &["init", "-q", "-b", "main"]);
    let initial = commit(&solo, "initial");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = seen.clone();

    let worktree = f
        .repos
        .create_worktree_with_progress(&solo, "HEAD", move |progress| {
            sink.lock().unwrap().push(progress)
        })
        .await
        .unwrap();

    assert_eq!(
        git(Path::new(&worktree.path), &["rev-parse", "HEAD"]),
        initial
    );
    assert_eq!(
        *seen.lock().unwrap(),
        vec![WorktreeProgress::Creating {
            branch: "HEAD".into(),
            offline: false,
        }]
    );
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
