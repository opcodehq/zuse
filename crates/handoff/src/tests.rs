use super::*;
use serde_json::json;

fn repository() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-b", "task/local-work"]).unwrap();
    git(
        dir.path(),
        &["config", "user.email", "test@example.invalid"],
    )
    .unwrap();
    git(dir.path(), &["config", "user.name", "Test"]).unwrap();
    fs::write(dir.path().join("tracked.txt"), "base\n").unwrap();
    fs::write(dir.path().join("deleted.txt"), "delete this\n").unwrap();
    fs::write(dir.path().join(".gitignore"), "ignored/\n").unwrap();
    git(dir.path(), &["add", "."]).unwrap();
    git(dir.path(), &["commit", "-m", "Initial state"]).unwrap();
    dir
}

#[test]
fn transfers_local_history_index_worktree_untracked_binary_and_conversation() {
    let source = repository();
    let root = source.path();
    fs::write(root.join("committed.txt"), "local commit\n").unwrap();
    git(root, &["add", "."]).unwrap();
    git(root, &["commit", "-m", "Local work"]).unwrap();
    fs::write(root.join("tracked.txt"), "staged\n").unwrap();
    fs::write(root.join("new-staged.txt"), "new\n").unwrap();
    git(root, &["add", "."]).unwrap();
    fs::write(root.join("tracked.txt"), "unstaged\n").unwrap();
    fs::remove_file(root.join("deleted.txt")).unwrap();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/data.bin"), [0, 255, 1, 0, 128]).unwrap();
    fs::create_dir(root.join("ignored")).unwrap();
    fs::write(root.join("ignored/secret"), "not transferred").unwrap();
    let history = json!({"messages":[{"role":"user","text":"Keep working"}],"model":"saved-model"});
    let checkpoint = capture(&root.join("src"), history.clone()).unwrap();
    let cloud = tempfile::tempdir().unwrap();
    let destination = cloud.path().join("checkout");
    let manifest = restore(&checkpoint.bytes, &checkpoint.sha256, &destination).unwrap();
    assert_eq!(manifest.conversation, history);
    assert_eq!(manifest.cwd, "src");
    assert_eq!(manifest.branch.as_deref(), Some("task/local-work"));
    for args in [
        vec!["rev-parse", "HEAD"],
        vec!["diff", "--cached", "--binary"],
        vec!["diff", "--binary"],
        vec!["status", "--porcelain", "-z"],
    ] {
        assert_eq!(
            git(root, &args).unwrap(),
            git(&destination, &args).unwrap(),
            "{args:?}"
        );
    }
    assert_eq!(
        fs::read(destination.join("src/data.bin")).unwrap(),
        [0, 255, 1, 0, 128]
    );
    assert!(!destination.join("ignored").exists());
    assert_eq!(
        fs::read(root.join("ignored/secret")).unwrap(),
        b"not transferred"
    );
    assert_eq!(
        text(git(&destination, &["rev-list", "--count", "HEAD"]).unwrap()).unwrap(),
        "2"
    );
}

#[test]
fn integrity_failure_and_existing_destination_do_not_change_any_files() {
    let source = repository();
    let checkpoint = capture(source.path(), json!({})).unwrap();
    let cloud = tempfile::tempdir().unwrap();
    let destination = cloud.path().join("checkout");
    assert!(restore(&checkpoint.bytes, "wrong", &destination).is_err());
    assert!(!destination.exists());
    fs::create_dir(&destination).unwrap();
    fs::write(destination.join("keep"), "keep").unwrap();
    assert!(restore(&checkpoint.bytes, &checkpoint.sha256, &destination).is_err());
    assert_eq!(fs::read(destination.join("keep")).unwrap(), b"keep");
}

#[cfg(unix)]
#[test]
fn refuses_untracked_and_tracked_symlinks_instead_of_dereferencing_them() {
    use std::os::unix::fs::symlink;
    let source = repository();
    symlink("/etc/passwd", source.path().join("link")).unwrap();
    assert!(capture(source.path(), json!({})).is_err());
    git(source.path(), &["add", "link"]).unwrap();
    assert!(capture(source.path(), json!({})).is_err());
    git(source.path(), &["commit", "-m", "Link fixture"]).unwrap();
    assert!(capture(source.path(), json!({})).is_err());
}

fn archive(entries: &[(&str, &[u8])]) -> Checkpoint {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        writer
            .start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(bytes).unwrap();
    }
    let bytes = writer.finish().unwrap().into_inner();
    Checkpoint {
        sha256: format!("{:x}", Sha256::digest(&bytes)),
        bytes,
    }
}

#[test]
fn refuses_malicious_archive_paths_before_publishing_a_checkout() {
    for name in [
        "../outside",
        "/absolute",
        "a/../../outside",
        "a/.git/config",
        "a\\outside",
        "C:/outside",
        "a/./b",
    ] {
        let checkpoint = archive(&[(name, b"bad")]);
        let cloud = tempfile::tempdir().unwrap();
        let destination = cloud.path().join("checkout");
        assert!(
            restore(&checkpoint.bytes, &checkpoint.sha256, &destination).is_err(),
            "{name}"
        );
        assert!(!destination.exists());
        assert_eq!(fs::read_dir(cloud.path()).unwrap().count(), 0);
    }
}

#[test]
fn receipt_survives_restart_and_retry_never_overwrites_received_work() {
    let source = repository();
    let checkpoint = capture(source.path(), json!({"conversation":"portable"})).unwrap();
    let cloud = tempfile::tempdir().unwrap();
    let receipt = receive::receive(
        cloud.path(),
        "transfer-1",
        &checkpoint.bytes,
        &checkpoint.sha256,
    )
    .unwrap();
    let (_, cwd) = receive::checkpoint(cloud.path(), &receipt).unwrap();
    fs::write(cwd.join("tracked.txt"), "cloud agent edits\n").unwrap();
    let retried = receive::receive(
        cloud.path(),
        "transfer-1",
        &checkpoint.bytes,
        &checkpoint.sha256,
    )
    .unwrap();
    assert_eq!(receipt, retried);
    assert_eq!(
        fs::read(cwd.join("tracked.txt")).unwrap(),
        b"cloud agent edits\n"
    );
    fs::write(source.path().join("tracked.txt"), "different\n").unwrap();
    let different = capture(source.path(), json!({})).unwrap();
    assert!(
        receive::receive(
            cloud.path(),
            "transfer-1",
            &different.bytes,
            &different.sha256
        )
        .is_err()
    );
    assert_eq!(
        fs::read(cwd.join("tracked.txt")).unwrap(),
        b"cloud agent edits\n"
    );
}

#[test]
fn expanded_archive_limit_is_checked_before_materialization() {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    writer
        .start_file(
            "manifest.json",
            zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated),
        )
        .unwrap();
    writer.write_all(&vec![0; MAX_BYTES + 1]).unwrap();
    let bytes = writer.finish().unwrap().into_inner();
    assert!(bytes.len() < MAX_BYTES);
    let sha256 = format!("{:x}", Sha256::digest(&bytes));
    let cloud = tempfile::tempdir().unwrap();
    assert!(receive::receive(cloud.path(), "expanded", &bytes, &sha256).is_err());
    assert_eq!(fs::read_dir(cloud.path()).unwrap().count(), 0);
}

#[test]
fn invalid_patch_does_not_publish_a_partial_checkout_or_receipt() {
    let source = repository();
    let original = capture(source.path(), json!({})).unwrap();
    let mut zip = zip::ZipArchive::new(Cursor::new(&original.bytes)).unwrap();
    let mut files = Vec::new();
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).unwrap();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        if entry.name() == "worktree.patch" {
            bytes = b"invalid patch".to_vec();
        }
        files.push((entry.name().to_owned(), bytes));
    }
    let parts: Vec<_> = files
        .iter()
        .map(|(name, data)| (name.as_str(), data.as_slice()))
        .collect();
    let broken = archive(&parts);
    let cloud = tempfile::tempdir().unwrap();
    assert!(receive::receive(cloud.path(), "broken", &broken.bytes, &broken.sha256).is_err());
    assert_eq!(fs::read_dir(cloud.path()).unwrap().count(), 0);
}

#[test]
fn manifests_without_intent_to_add_paths_keep_the_original_format() {
    let source = repository();
    let checkpoint = capture(source.path(), json!({})).unwrap();
    let mut zip = zip::ZipArchive::new(Cursor::new(&checkpoint.bytes)).unwrap();
    let mut manifest = String::new();
    zip.by_name("manifest.json")
        .unwrap()
        .read_to_string(&mut manifest)
        .unwrap();
    assert!(!manifest.contains("intentToAdd"), "{manifest}");
}
