//! M5a integration: repos/worktrees, folder listing, checkout-diff capture + sync,
//! terminals, and the RPC dispatch for each new method over the memory transport.

use std::path::Path;
use std::sync::Arc;

#[cfg(target_os = "linux")]
use std::os::unix::ffi::OsStringExt;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;

use zuse_engine::{
    EngineCore, HarnessRegistry, Repos, Terminals, capture_diff, discard_working_tree,
};

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

async fn git(cwd: &Path, args: &[&str]) {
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

async fn git_stdout(cwd: &Path, args: &[&str]) -> String {
    let output = tokio::process::Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .await
        .expect("git spawns");
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// Init a repo at `dir` with one committed file `a.txt`.
async fn init_repo(dir: &Path) {
    std::fs::create_dir_all(dir).expect("repo dir");
    git(dir, &["init", "-b", "main"]).await;
    std::fs::write(dir.join("a.txt"), "one\ntwo\n").expect("write a.txt");
    git(dir, &["add", "."]).await;
    git(dir, &["commit", "-m", "initial"]).await;
}

fn test_repos(data_dir: &Path) -> Repos {
    Repos::with_worktrees_root(data_dir, "device-test", data_dir.join("worktrees"))
}

fn assemble(dir: &Path) -> EngineCore {
    std::fs::create_dir_all(dir).expect("data dir");
    EngineCore::assemble(
        dir,
        Arc::new(HarnessRegistry::new()),
        zuse_protocol::HarnessId::Mock,
        None,
    )
    .expect("engine assembles")
}

// ---------------------------------------------------------------------------
// Repos
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fetch_all_updates_only_remote_tracking_refs() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo_dir = tmp.path().join("fetch-repo");
    let remote_dir = tmp.path().join("remote.git");
    init_repo(&repo_dir).await;
    git(
        tmp.path(),
        &["init", "--bare", remote_dir.to_str().unwrap()],
    )
    .await;
    git(
        &repo_dir,
        &["remote", "add", "origin", remote_dir.to_str().unwrap()],
    )
    .await;
    git(&repo_dir, &["push", "-u", "origin", "main"]).await;

    let peer_dir = tmp.path().join("peer");
    git(
        tmp.path(),
        &[
            "clone",
            remote_dir.to_str().unwrap(),
            peer_dir.to_str().unwrap(),
        ],
    )
    .await;
    git(&peer_dir, &["checkout", "main"]).await;
    std::fs::write(peer_dir.join("remote.txt"), "remote\n").expect("remote file");
    git(&peer_dir, &["add", "."]).await;
    git(&peer_dir, &["commit", "-m", "remote commit"]).await;
    git(&peer_dir, &["push", "origin", "main"]).await;

    std::fs::write(repo_dir.join("a.txt"), "staged locally\n").expect("local edit");
    git(&repo_dir, &["add", "a.txt"]).await;
    std::fs::write(repo_dir.join("untracked.txt"), "untracked\n").expect("untracked file");
    let head_before = git_stdout(&repo_dir, &["rev-parse", "HEAD"]).await;
    let branch_before = git_stdout(&repo_dir, &["branch", "--show-current"]).await;
    let status_before = git_stdout(&repo_dir, &["status", "--porcelain=v1"]).await;
    let remote_before = git_stdout(&repo_dir, &["rev-parse", "origin/main"]).await;

    test_repos(&tmp.path().join("data"))
        .fetch_all(&repo_dir)
        .await
        .expect("fetch all");

    assert_ne!(
        git_stdout(&repo_dir, &["rev-parse", "origin/main"]).await,
        remote_before
    );
    assert_eq!(
        git_stdout(&repo_dir, &["rev-parse", "HEAD"]).await,
        head_before
    );
    assert_eq!(
        git_stdout(&repo_dir, &["branch", "--show-current"]).await,
        branch_before
    );
    assert_eq!(
        git_stdout(&repo_dir, &["status", "--porcelain=v1"]).await,
        status_before
    );
}

// ---------------------------------------------------------------------------
// Folder lister
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Diff capture
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
#[tokio::test]
async fn diff_capture_marks_non_utf8_paths_partial_and_discard_refuses_them() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo_dir = tmp.path().join("repo");
    init_repo(&repo_dir).await;
    let repos = test_repos(&tmp.path().join("data"));

    let invalid_name = std::ffi::OsString::from_vec(b"untracked-\xff.txt".to_vec());
    let invalid_path = repo_dir.join(&invalid_name);
    std::fs::write(&invalid_path, "must survive\n").expect("invalid UTF-8 path");

    let snapshot = capture_diff(&repos, &repo_dir).await.expect("snapshot");
    assert!(snapshot.truncated, "path cannot be represented losslessly");
    let error = discard_working_tree(&repos, &repo_dir, &snapshot.checksum)
        .await
        .expect_err("partial snapshot must not be discarded");
    assert!(error.to_string().contains("partial diff"), "{error}");
    assert!(invalid_path.exists());
}

#[tokio::test]
async fn discard_working_tree_restores_tracked_staged_and_untracked_only() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo_dir = tmp.path().join("repo");
    init_repo(&repo_dir).await;
    let repos = test_repos(&tmp.path().join("data"));

    std::fs::write(repo_dir.join(".gitignore"), "ignored.log\n").expect("gitignore");
    std::fs::write(repo_dir.join("deleted.txt"), "delete me\n").expect("deleted fixture");
    std::fs::write(repo_dir.join("old.txt"), "rename me\n").expect("rename fixture");
    git(&repo_dir, &["add", ".gitignore", "deleted.txt", "old.txt"]).await;
    git(&repo_dir, &["commit", "-m", "fixtures"]).await;

    let other_worktree = tmp.path().join("other-worktree");
    git(
        &repo_dir,
        &[
            "worktree",
            "add",
            "-b",
            "other",
            other_worktree.to_str().unwrap(),
        ],
    )
    .await;
    std::fs::write(other_worktree.join("a.txt"), "other worktree edit\n")
        .expect("other worktree edit");

    std::fs::write(repo_dir.join("a.txt"), "staged\n").expect("staged edit");
    git(&repo_dir, &["add", "a.txt"]).await;
    std::fs::write(repo_dir.join("a.txt"), "staged then unstaged\n").expect("unstaged edit");
    std::fs::remove_file(repo_dir.join("deleted.txt")).expect("delete tracked");
    git(&repo_dir, &["mv", "old.txt", "new.txt"]).await;
    std::fs::write(repo_dir.join("new.txt"), "renamed and edited\n").expect("edit rename");
    std::fs::write(repo_dir.join("staged-new.txt"), "staged new\n").expect("staged new");
    git(&repo_dir, &["add", "staged-new.txt"]).await;
    std::fs::write(repo_dir.join("untracked.txt"), "untracked\n").expect("untracked");
    std::fs::create_dir(repo_dir.join("untracked-dir")).expect("untracked dir");
    std::fs::write(repo_dir.join("untracked-dir/file.txt"), "nested\n").expect("nested file");
    std::fs::write(repo_dir.join(":(glob)*"), "literal pathspec\n").expect("magic path");
    std::fs::write(repo_dir.join("ignored.log"), "keep me\n").expect("ignored");

    let head_before = git_stdout(&repo_dir, &["rev-parse", "HEAD"]).await;
    let snapshot = capture_diff(&repos, &repo_dir)
        .await
        .expect("dirty snapshot");
    let clean = discard_working_tree(&repos, &repo_dir, &snapshot.checksum)
        .await
        .expect("discard succeeds");

    assert!(clean.files.is_empty());
    assert!(clean.patch.is_empty());
    assert_eq!(
        git_stdout(&repo_dir, &["rev-parse", "HEAD"]).await,
        head_before
    );
    assert!(
        git_stdout(&repo_dir, &["status", "--porcelain=v1"])
            .await
            .is_empty()
    );
    assert_eq!(
        std::fs::read_to_string(repo_dir.join("a.txt")).unwrap(),
        "one\ntwo\n"
    );
    assert!(repo_dir.join("deleted.txt").exists());
    assert!(repo_dir.join("old.txt").exists());
    assert!(!repo_dir.join("new.txt").exists());
    assert!(!repo_dir.join("staged-new.txt").exists());
    assert!(!repo_dir.join("untracked.txt").exists());
    assert!(!repo_dir.join("untracked-dir").exists());
    assert!(!repo_dir.join(":(glob)*").exists());
    assert_eq!(
        std::fs::read_to_string(repo_dir.join("ignored.log")).unwrap(),
        "keep me\n"
    );
    assert_eq!(
        std::fs::read_to_string(other_worktree.join("a.txt")).unwrap(),
        "other worktree edit\n"
    );
}

#[tokio::test]
async fn discard_working_tree_rejects_stale_snapshot_without_mutating_files() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo_dir = tmp.path().join("repo");
    init_repo(&repo_dir).await;
    let repos = test_repos(&tmp.path().join("data"));

    std::fs::write(repo_dir.join("a.txt"), "first edit\n").expect("first edit");
    let snapshot = capture_diff(&repos, &repo_dir).await.expect("snapshot");
    std::fs::write(repo_dir.join("a.txt"), "external edit\n").expect("external edit");
    std::fs::write(repo_dir.join("new.txt"), "external file\n").expect("external file");

    let error = discard_working_tree(&repos, &repo_dir, &snapshot.checksum)
        .await
        .expect_err("stale snapshot rejected");
    assert!(error.to_string().contains("changed since"), "{error}");
    assert_eq!(
        std::fs::read_to_string(repo_dir.join("a.txt")).unwrap(),
        "external edit\n"
    );
    assert!(repo_dir.join("new.txt").exists());
}

#[tokio::test]
async fn discard_working_tree_never_removes_an_untracked_nested_repository() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo_dir = tmp.path().join("repo");
    init_repo(&repo_dir).await;
    let nested = repo_dir.join("nested");
    std::fs::create_dir(&nested).expect("nested dir");
    git(&nested, &["init", "-b", "main"]).await;
    std::fs::write(nested.join("keep.txt"), "nested data\n").expect("nested file");
    let repos = test_repos(&tmp.path().join("data"));
    let snapshot = capture_diff(&repos, &repo_dir).await.expect("snapshot");

    let error = discard_working_tree(&repos, &repo_dir, &snapshot.checksum)
        .await
        .expect_err("nested repository is retained");
    assert!(error.to_string().contains("nested repository"), "{error}");
    assert_eq!(
        std::fs::read_to_string(nested.join("keep.txt")).unwrap(),
        "nested data\n"
    );
    assert!(nested.join(".git").exists());
}

#[tokio::test]
async fn discard_working_tree_refuses_a_dirty_submodule_before_mutating() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let upstream = tmp.path().join("upstream");
    init_repo(&upstream).await;
    let repo_dir = tmp.path().join("repo");
    init_repo(&repo_dir).await;
    git(
        &repo_dir,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            upstream.to_str().unwrap(),
            "sub",
        ],
    )
    .await;
    git(&repo_dir, &["commit", "-m", "submodule"]).await;
    std::fs::write(repo_dir.join("sub/a.txt"), "submodule edit\n").expect("submodule edit");
    std::fs::write(repo_dir.join("a.txt"), "parent edit\n").expect("parent edit");
    std::fs::write(repo_dir.join("untracked.txt"), "untracked\n").expect("untracked");
    let repos = test_repos(&tmp.path().join("data"));
    let snapshot = capture_diff(&repos, &repo_dir).await.expect("snapshot");

    let error = discard_working_tree(&repos, &repo_dir, &snapshot.checksum)
        .await
        .expect_err("dirty submodule is refused");
    assert!(error.to_string().contains("submodule"), "{error}");
    // All-or-nothing: nothing else was discarded either.
    assert_eq!(
        std::fs::read_to_string(repo_dir.join("sub/a.txt")).unwrap(),
        "submodule edit\n"
    );
    assert_eq!(
        std::fs::read_to_string(repo_dir.join("a.txt")).unwrap(),
        "parent edit\n"
    );
    assert!(repo_dir.join("untracked.txt").exists());
}

#[tokio::test]
async fn discard_working_tree_refuses_a_tracked_file_replaced_by_a_directory() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo_dir = tmp.path().join("repo");
    init_repo(&repo_dir).await;
    std::fs::write(repo_dir.join(".gitignore"), "*.log\n").expect("gitignore");
    std::fs::write(repo_dir.join("tracked"), "file\n").expect("tracked");
    git(&repo_dir, &["add", ".gitignore", "tracked"]).await;
    git(&repo_dir, &["commit", "-m", "fixtures"]).await;
    // Only an ignored file lives in the replacing directory, so status reports
    // just ` D tracked`; restoring it would delete the ignored file.
    std::fs::remove_file(repo_dir.join("tracked")).expect("remove tracked");
    std::fs::create_dir(repo_dir.join("tracked")).expect("replacing dir");
    std::fs::write(repo_dir.join("tracked/keep.log"), "keep me\n").expect("ignored");
    let repos = test_repos(&tmp.path().join("data"));
    let snapshot = capture_diff(&repos, &repo_dir).await.expect("snapshot");

    let error = discard_working_tree(&repos, &repo_dir, &snapshot.checksum)
        .await
        .expect_err("directory replacement is refused");
    assert!(error.to_string().contains("directory"), "{error}");
    assert_eq!(
        std::fs::read_to_string(repo_dir.join("tracked/keep.log")).unwrap(),
        "keep me\n"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn discard_working_tree_removes_untracked_symlinks_without_following_them() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo_dir = tmp.path().join("repo");
    init_repo(&repo_dir).await;
    let outside = tmp.path().join("outside");
    std::fs::create_dir(&outside).expect("outside dir");
    std::fs::write(outside.join("precious.txt"), "outside\n").expect("outside file");
    std::os::unix::fs::symlink(&outside, repo_dir.join("dir-link")).expect("dir symlink");
    std::os::unix::fs::symlink(outside.join("precious.txt"), repo_dir.join("file-link"))
        .expect("file symlink");
    let repos = test_repos(&tmp.path().join("data"));
    let snapshot = capture_diff(&repos, &repo_dir).await.expect("snapshot");

    discard_working_tree(&repos, &repo_dir, &snapshot.checksum)
        .await
        .expect("discard succeeds");
    assert!(std::fs::symlink_metadata(repo_dir.join("dir-link")).is_err());
    assert!(std::fs::symlink_metadata(repo_dir.join("file-link")).is_err());
    assert_eq!(
        std::fs::read_to_string(outside.join("precious.txt")).unwrap(),
        "outside\n"
    );
}

// ---------------------------------------------------------------------------
// Spaces sync (git presence stamping + orphan sweep) via EngineCore
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn delete_space_cascades_chats_and_sessions() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let folder = tmp.path().join("folder");
    std::fs::create_dir_all(&folder).expect("folder");

    let core = assemble(&tmp.path().join("data"));
    core.workspace
        .create_space(
            "space-1",
            &core.device_id,
            &folder.to_string_lossy(),
            None,
            false,
        )
        .expect("space row");
    core.workspace
        .create_chat("chat-1", Some("space-1"), None, None, None)
        .expect("chat row");
    let chat = core
        .workspace
        .chat("chat-1")
        .expect("read")
        .expect("exists");
    assert_eq!(chat.space_id.as_deref(), Some("space-1"));
    assert_eq!(chat.device_id, core.device_id);
    assert_eq!(chat.cwd.as_deref(), Some(&*folder.to_string_lossy()));

    let deleted = core.workspace.delete_space("space-1").expect("cascade");
    assert!(deleted.existed);
    assert_eq!(deleted.chat_ids, vec!["chat-1".to_string()]);
    assert!(core.workspace.chat("chat-1").expect("read").is_none());
    assert!(core.workspace.read_spaces().expect("spaces").is_empty());
    core.shutdown().await;
}

// ---------------------------------------------------------------------------
// Diff sync (watchers + workspace branch upkeep) via EngineCore
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Terminals
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn terminal_guards_input_size_and_cwd() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let terminals = Terminals::new();
    assert!(
        terminals
            .open_with_shell("/definitely/not/a/dir", 80, 24, Some("/bin/sh"))
            .is_err(),
        "bad cwd rejected"
    );
    let session = terminals
        .open_with_shell(&tmp.path().to_string_lossy(), 80, 24, Some("/bin/sh"))
        .expect("open sh");
    let huge = BASE64.encode(vec![b'x'; 65 * 1024]);
    assert!(
        terminals.write(&session.id, &huge).is_err(),
        "oversized input rejected"
    );
    terminals.close(&session.id).expect("close");
}

// ---------------------------------------------------------------------------
// RPC dispatch over the in-memory transport
// ---------------------------------------------------------------------------
