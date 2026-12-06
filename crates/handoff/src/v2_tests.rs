use super::*;
use serde_json::json;

fn g(root: &Path, args: &[&str]) -> String {
    String::from_utf8(git(root, args, "run a test command").unwrap())
        .unwrap()
        .trim()
        .to_owned()
}

fn raw(root: &Path, args: &[&str]) -> Vec<u8> {
    git(root, args, "run a test command").unwrap()
}

/// A bare "Git host", a source clone with an unpushed feature branch, and a
/// folder for destinations.
struct Fixture {
    _dir: tempfile::TempDir,
    host: PathBuf,
    source: PathBuf,
    root: PathBuf,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let host = root.join("host.git");
    let seed = root.join("seed");
    fs::create_dir(&seed).unwrap();
    g(&seed, &["init", "-q", "-b", "main"]);
    fs::write(seed.join("tracked.txt"), "base\n").unwrap();
    fs::write(seed.join("deleted.txt"), "delete me\n").unwrap();
    fs::write(seed.join(".gitignore"), ".env\nnode_modules/\n").unwrap();
    fs::write(seed.join("run.sh"), "#!/bin/sh\n").unwrap();
    g(&seed, &["add", "."]);
    g(&seed, &["commit", "-q", "-m", "base"]);
    g(
        &root,
        &[
            "clone",
            "-q",
            "--bare",
            seed.to_str().unwrap(),
            host.to_str().unwrap(),
        ],
    );
    let source = root.join("source");
    g(
        &root,
        &[
            "clone",
            "-q",
            host.to_str().unwrap(),
            source.to_str().unwrap(),
        ],
    );
    Fixture {
        _dir: dir,
        host,
        source,
        root,
    }
}

fn clone_host(f: &Fixture, name: &str) -> PathBuf {
    let dest = f.root.join(name);
    g(
        &f.root,
        &[
            "clone",
            "-q",
            f.host.to_str().unwrap(),
            dest.to_str().unwrap(),
        ],
    );
    dest
}

fn round_trip(f: &Fixture, cwd: &Path, destination: &Path) -> (Manifest, Restored) {
    let checkpoint = capture(cwd, json!({"messages": ["hello"]}), vec![]).unwrap();
    let opened = open(
        checkpoint.file.path(),
        &checkpoint.sha256,
        &f.root.join("scratch"),
    )
    .unwrap();
    let restored = restore(&opened, destination).unwrap();
    (checkpoint.manifest, restored)
}

fn same_state(source: &Path, destination: &Path) {
    for args in [
        vec!["rev-parse", "HEAD"],
        vec!["diff", "--cached", "--binary"],
        vec!["diff", "--binary"],
        vec!["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    ] {
        assert_eq!(raw(source, &args), raw(destination, &args), "{args:?}");
    }
}

#[test]
fn moves_unpushed_commits_staged_unstaged_and_untracked_work_each_as_it_was() {
    let f = fixture();
    let s = &f.source;
    g(s, &["switch", "-q", "-c", "feature"]);
    fs::write(s.join("committed.txt"), "one\n").unwrap();
    g(s, &["add", "."]);
    g(s, &["commit", "-q", "-m", "one"]);
    fs::write(s.join("committed.txt"), "two\n").unwrap();
    g(s, &["commit", "-q", "-am", "two"]);
    // Staged and unstaged versions of one file differ.
    fs::write(s.join("tracked.txt"), "staged\n").unwrap();
    fs::write(s.join("new-staged.txt"), "new\n").unwrap();
    g(s, &["add", "tracked.txt", "new-staged.txt"]);
    fs::write(s.join("tracked.txt"), "unstaged\n").unwrap();
    fs::remove_file(s.join("deleted.txt")).unwrap();
    fs::create_dir_all(s.join("src/nested")).unwrap();
    fs::write(s.join("src/nested/data.bin"), [0u8, 255, 1, 0, 128]).unwrap();
    fs::write(s.join("intent.txt"), "intent\n").unwrap();
    g(s, &["add", "-N", "intent.txt"]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(s.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink("nested/data.bin", s.join("src/inside-link")).unwrap();
        std::os::unix::fs::symlink("/etc/hostname", s.join("outside-link")).unwrap();
        std::os::unix::fs::symlink("../../outside", s.join("src/escaping-link")).unwrap();
    }
    fs::write(s.join(".env"), "SECRET=1\n").unwrap();
    fs::create_dir(s.join("node_modules")).unwrap();
    fs::write(s.join("node_modules/pkg.js"), "x").unwrap();
    fs::write(
        s.join("big.log"),
        vec![b'x'; (MAX_UNTRACKED_FILE_BYTES + 1) as usize],
    )
    .unwrap();

    let before_refs = g(s, &["for-each-ref"]);
    let before_index = fs::read(s.join(".git/index")).unwrap();
    let destination = clone_host(&f, "dest");
    let base = g(s, &["rev-parse", "origin/main"]);
    let (manifest, restored) = round_trip(&f, &s.join("src"), &destination);

    assert_eq!(manifest.base.as_deref(), Some(base.as_str()));
    assert_eq!(manifest.base_ref.as_deref(), Some("origin/main"));
    assert_eq!(manifest.moved.commits, 2);
    assert_eq!(manifest.cwd, "src");
    assert_eq!(restored.branch.as_deref(), Some("feature"));
    assert_eq!(
        restored.cwd,
        fs::canonicalize(destination.join("src")).unwrap()
    );
    assert_eq!(manifest.moved.staged, ["new-staged.txt", "tracked.txt"]);
    assert!(manifest.moved.unstaged.contains(&"deleted.txt".to_owned()));
    assert!(
        manifest
            .moved
            .untracked
            .contains(&"src/nested/data.bin".to_owned())
    );
    assert_eq!(manifest.intent_to_add, ["intent.txt"]);
    let reason = |path: &str| {
        manifest
            .left_behind
            .iter()
            .find(|l| l.path == path)
            .map(|l| l.reason)
    };
    assert_eq!(reason("big.log"), Some(LeftReason::LargeUntracked));
    assert_eq!(reason(".env"), Some(LeftReason::Ignored));
    assert_eq!(reason("node_modules/"), Some(LeftReason::Ignored));
    #[cfg(unix)]
    {
        assert_eq!(reason("outside-link"), Some(LeftReason::OutsideLink));
        assert_eq!(reason("src/escaping-link"), Some(LeftReason::OutsideLink));
        assert_eq!(
            fs::read_link(destination.join("src/inside-link")).unwrap(),
            Path::new("nested/data.bin")
        );
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(destination.join("run.sh"))
                .unwrap()
                .permissions()
                .mode()
                & 0o111,
            0o111
        );
    }

    // The left-behind files are the only difference from the source.
    #[cfg(unix)]
    for link in ["outside-link", "src/escaping-link"] {
        fs::remove_file(s.join(link)).unwrap();
    }
    fs::remove_file(s.join("big.log")).unwrap();
    same_state(s, &destination);
    assert_eq!(
        fs::read(destination.join("src/nested/data.bin")).unwrap(),
        [0, 255, 1, 0, 128]
    );
    assert!(!destination.join(".env").exists());
    assert!(!destination.join("node_modules").exists());

    // Capture changed nothing on the source.
    assert_eq!(g(s, &["for-each-ref"]), before_refs);
    assert_eq!(fs::read(s.join(".git/index")).unwrap(), before_index);
    assert_eq!(g(s, &["stash", "list"]), "");
    // The destination keeps the checkpoint reachable for a later move back.
    assert!(
        g(
            &destination,
            &["for-each-ref", "refs/zuse/handoff/received/"]
        )
        .contains(&manifest.checkpoint)
    );
}

#[test]
fn bundle_starts_at_the_pushed_branch_and_needs_the_base_on_the_destination() {
    let f = fixture();
    let s = &f.source;
    g(s, &["switch", "-q", "-c", "feature"]);
    fs::write(s.join("pushed.txt"), "pushed\n").unwrap();
    g(s, &["add", "."]);
    g(s, &["commit", "-q", "-m", "pushed"]);
    g(s, &["push", "-q", "-u", "origin", "feature"]);
    let pushed = g(s, &["rev-parse", "HEAD"]);
    fs::write(s.join("local.txt"), "local\n").unwrap();
    g(s, &["add", "."]);
    g(s, &["commit", "-q", "-m", "local"]);
    let checkpoint = capture(s, json!(null), vec![]).unwrap();
    assert_eq!(checkpoint.manifest.base.as_deref(), Some(pushed.as_str()));
    assert_eq!(
        checkpoint.manifest.base_ref.as_deref(),
        Some("origin/feature")
    );
    assert_eq!(checkpoint.manifest.moved.commits, 1);

    // A destination that never fetched the base is told to fetch it.
    let stale = f.root.join("stale");
    fs::create_dir(&stale).unwrap();
    g(&stale, &["init", "-q"]);
    let opened = open(
        checkpoint.file.path(),
        &checkpoint.sha256,
        &f.root.join("scratch"),
    )
    .unwrap();
    let error = restore(&opened, &stale).unwrap_err().to_string();
    assert!(error.contains("missing the base commit"), "{error}");

    let destination = clone_host(&f, "dest");
    restore(&opened, &destination).unwrap();
    same_state(s, &destination);
}

#[test]
fn repository_without_a_remote_bundles_all_history_into_an_empty_repository() {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let source = root.join("source");
    fs::create_dir(&source).unwrap();
    g(&source, &["init", "-q", "-b", "work"]);
    fs::write(source.join("a.txt"), "a\n").unwrap();
    g(&source, &["add", "."]);
    g(&source, &["commit", "-q", "-m", "a"]);
    fs::write(source.join("a.txt"), "changed\n").unwrap();
    let checkpoint = capture(&source, json!({}), vec![]).unwrap();
    assert!(checkpoint.manifest.base.is_none());
    let destination = root.join("dest");
    fs::create_dir(&destination).unwrap();
    g(&destination, &["init", "-q"]);
    let opened = open(
        checkpoint.file.path(),
        &checkpoint.sha256,
        &root.join("scratch"),
    )
    .unwrap();
    let restored = restore(&opened, &destination).unwrap();
    assert_eq!(restored.branch.as_deref(), Some("work"));
    same_state(&source, &destination);
}

#[test]
fn refuses_merge_rebase_cherry_pick_revert_and_bisect_in_progress() {
    let f = fixture();
    let s = &f.source;
    for (marker, word) in [
        ("MERGE_HEAD", "merge"),
        ("rebase-merge", "rebase"),
        ("rebase-apply", "rebase"),
        ("CHERRY_PICK_HEAD", "cherry-pick"),
        ("REVERT_HEAD", "revert"),
        ("BISECT_LOG", "bisect"),
    ] {
        let path = s.join(".git").join(marker);
        if marker.starts_with("rebase") {
            fs::create_dir(&path).unwrap();
        } else {
            fs::write(&path, "x\n").unwrap();
        }
        let error = capture(s, json!(null), vec![]).err().unwrap().to_string();
        assert!(error.contains(word), "{marker}: {error}");
        if path.is_dir() {
            fs::remove_dir(&path).unwrap();
        } else {
            fs::remove_file(&path).unwrap();
        }
    }
    capture(s, json!(null), vec![]).unwrap();
}

#[test]
fn an_existing_branch_with_other_commits_is_never_moved() {
    let f = fixture();
    let s = &f.source;
    g(s, &["switch", "-q", "-c", "feature"]);
    fs::write(s.join("x.txt"), "x\n").unwrap();
    g(s, &["add", "."]);
    g(s, &["commit", "-q", "-m", "x"]);
    let destination = clone_host(&f, "dest");
    g(&destination, &["branch", "feature", "origin/main"]);
    let users = g(&destination, &["rev-parse", "feature"]);
    let (_, restored) = round_trip(&f, s, &destination);
    assert_eq!(restored.branch.as_deref(), Some("feature-handoff"));
    assert_eq!(g(&destination, &["rev-parse", "feature"]), users);
    same_state(s, &destination);
}

#[test]
fn restores_into_a_new_worktree_of_the_users_clone_while_the_branch_is_checked_out_there() {
    let f = fixture();
    let s = &f.source;
    fs::write(s.join("tracked.txt"), "edited on main\n").unwrap();
    let clone = clone_host(&f, "users-clone");
    let worktree = f.root.join("handoff-worktree");
    let base = g(s, &["rev-parse", "origin/main"]);
    g(
        &clone,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            worktree.to_str().unwrap(),
            &base,
        ],
    );
    let (_, restored) = round_trip(&f, s, &worktree);
    // `main` is checked out in the user's clone, so the work lands beside it.
    assert_eq!(restored.branch.as_deref(), Some("main-handoff"));
    assert_eq!(
        fs::read_to_string(worktree.join("tracked.txt")).unwrap(),
        "edited on main\n"
    );
    assert_eq!(g(&clone, &["status", "--porcelain"]), "");
}

#[test]
fn refuses_a_destination_with_changes_and_a_damaged_archive() {
    let f = fixture();
    let checkpoint = capture(&f.source, json!(null), vec![]).unwrap();
    assert!(open(checkpoint.file.path(), "0000", &f.root.join("scratch")).is_err());
    let opened = open(
        checkpoint.file.path(),
        &checkpoint.sha256,
        &f.root.join("scratch"),
    )
    .unwrap();
    let destination = clone_host(&f, "dest");
    fs::write(destination.join("mine.txt"), "mine\n").unwrap();
    let error = restore(&opened, &destination).unwrap_err().to_string();
    assert!(error.contains("changes of its own"), "{error}");
    assert_eq!(
        fs::read_to_string(destination.join("mine.txt")).unwrap(),
        "mine\n"
    );
}

#[test]
fn changed_lfs_files_stay_behind_and_committed_pointers_move() {
    let f = fixture();
    let s = &f.source;
    fs::write(
        s.join(".gitattributes"),
        "*.psd filter=lfs diff=lfs merge=lfs -text\n",
    )
    .unwrap();
    let pointer = "version https://git-lfs.github.com/spec/v1\noid sha256:abc\nsize 3\n";
    fs::write(s.join("art.psd"), pointer).unwrap();
    g(s, &["add", "."]);
    g(s, &["commit", "-q", "-m", "lfs"]);
    fs::write(s.join("art.psd"), "real binary content").unwrap();
    fs::write(s.join("new.psd"), "untracked lfs").unwrap();
    let destination = clone_host(&f, "dest");
    let (manifest, _) = round_trip(&f, s, &destination);
    let reasons: Vec<_> = manifest
        .left_behind
        .iter()
        .filter(|l| l.reason == LeftReason::LfsChange)
        .map(|l| l.path.as_str())
        .collect();
    assert_eq!(reasons, ["art.psd", "new.psd"]);
    assert_eq!(
        fs::read_to_string(destination.join("art.psd")).unwrap(),
        pointer
    );
    assert!(!destination.join("new.psd").exists());
}

#[test]
fn attachments_round_trip_and_unknown_entries_are_refused() {
    let f = fixture();
    let checkpoint = capture(
        &f.source,
        json!(null),
        vec![Attachment {
            name: "session.jsonl".into(),
            bytes: b"{\"cwd\":\"/x\"}\n".to_vec(),
        }],
    )
    .unwrap();
    let opened = open(
        checkpoint.file.path(),
        &checkpoint.sha256,
        &f.root.join("scratch"),
    )
    .unwrap();
    assert_eq!(
        opened.attachment("session.jsonl").unwrap().unwrap(),
        b"{\"cwd\":\"/x\"}\n"
    );
    assert!(opened.attachment("other").unwrap().is_none());
    assert!(
        capture(
            &f.source,
            json!(null),
            vec![Attachment {
                name: "../escape".into(),
                bytes: vec![],
            }],
        )
        .is_err()
    );
}

#[test]
fn links_are_judged_by_where_they_resolve() {
    assert!(!link_escapes("a/b/link", b"../c"));
    assert!(!link_escapes("link", b"./x/../y"));
    assert!(link_escapes("a/link", b"../../c"));
    assert!(link_escapes("link", b"/etc/passwd"));
    assert!(link_escapes("link", b"C:\\x"));
    assert!(link_escapes("link", b""));
}

#[test]
fn nested_repositories_stay_behind() {
    let f = fixture();
    let nested = f.source.join("vendor/tool");
    fs::create_dir_all(&nested).unwrap();
    g(&nested, &["init", "-q"]);
    fs::write(nested.join("x"), "x").unwrap();
    let checkpoint = capture(&f.source, json!(null), vec![]).unwrap();
    assert!(checkpoint.manifest.left_behind.contains(&LeftBehind {
        path: "vendor/tool".into(),
        reason: LeftReason::NestedRepository,
        bytes: None,
    }));
    assert!(checkpoint.manifest.moved.untracked.is_empty());
}

#[test]
fn linux_and_macos_style_roots_round_trip_with_a_relative_cwd() {
    // The manifest records the source root only for rewriting recorded paths;
    // restore never uses it, so a Linux source restores under any home folder.
    let f = fixture();
    fs::create_dir_all(f.source.join("pkg/app")).unwrap();
    fs::write(f.source.join("pkg/app/x.txt"), "x").unwrap();
    let checkpoint = capture(&f.source.join("pkg/app"), json!(null), vec![]).unwrap();
    assert_eq!(checkpoint.manifest.cwd, "pkg/app");
    assert_eq!(checkpoint.manifest.source_root, f.source.to_str().unwrap());
    let destination = clone_host(&f, "Users-me-zuse-cloud-handoff");
    let opened = open(
        checkpoint.file.path(),
        &checkpoint.sha256,
        &f.root.join("scratch"),
    )
    .unwrap();
    let restored = restore(&opened, &destination).unwrap();
    assert!(restored.cwd.ends_with("pkg/app"));
    assert_eq!(fs::read(restored.cwd.join("x.txt")).unwrap(), b"x");
}
