//! Archive verification scratch: where it lives, how much it may use, and
//! that nothing a verification wrote outlives it.
use super::*;

#[test]
fn scratch_lives_in_the_configured_directory_or_the_temp_directory() {
    assert_eq!(
        scratch_root_from(Some("/home/zuse/recovery-scratch".into())),
        Path::new("/home/zuse/recovery-scratch/zuse-recovery-scratch")
    );
    // Empty or relative values are not trusted: fall back to the temp directory.
    for value in ["", "relative/scratch"] {
        assert_eq!(
            scratch_root_from(Some(value.into())),
            std::env::temp_dir().join("zuse-recovery-scratch")
        );
    }
    assert_eq!(
        scratch_root_from(None),
        std::env::temp_dir().join("zuse-recovery-scratch")
    );
}

#[test]
fn scratch_limit_parses_positive_byte_counts_only() {
    assert_eq!(scratch_limit_from(Some("4294967296")), Some(4 << 30));
    assert_eq!(scratch_limit_from(Some(" 1024 ")), Some(1024));
    for value in [None, Some(""), Some("0"), Some("-5"), Some("4G")] {
        assert_eq!(scratch_limit_from(value), None, "{value:?}");
    }
}

#[test]
fn a_backup_must_fit_free_space_and_the_cap_with_the_margin() {
    // The production failure: a 16 MB tmpfs cannot hold a ~400 MB backup.
    assert_eq!(
        scratch_fits(16 << 20, None, verification_bytes(105)),
        Err("recovery_scratch_insufficient")
    );
    // Even an empty backup needs the margin.
    assert!(scratch_fits(16 << 20, None, 0).is_err());
    // A disk-backed volume holds it, within the cap.
    assert!(scratch_fits(10 << 30, Some(4 << 30), verification_bytes(266)).is_ok());
    // The cap applies even when the disk has room.
    assert_eq!(
        scratch_fits(10 << 30, Some(1 << 30), verification_bytes(266)),
        Err("recovery_scratch_insufficient")
    );
    // Free space applies even when the cap is generous.
    assert!(scratch_fits(512 << 20, Some(4 << 30), verification_bytes(266)).is_err());
    assert_eq!(verification_bytes(105), 420 << 20);
    assert_eq!(verification_bytes(u64::MAX), u64::MAX);
    // The failure is handled as a full scratch disk, which asks for attention.
    assert_eq!(
        crate::runtime::recovery::classify_verification("recovery_scratch_insufficient"),
        crate::runtime::recovery::VerificationFailure::ScratchFull
    );
    assert_eq!(
        crate::runtime::recovery::classify_verification("recovery_scratch_unavailable"),
        crate::runtime::recovery::VerificationFailure::ScratchFull
    );
}

#[test]
fn preflight_reads_the_real_directory_and_refuses_before_any_work() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("scratch");
    assert!(scratch_preflight_in(&root, None, 0).is_ok());
    assert!(root.is_dir(), "the scratch directory is created");
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(&root).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700, "private even when preflight refuses");
    assert_eq!(
        scratch_preflight_in(&root, Some(SCRATCH_MARGIN), 1),
        Err("recovery_scratch_insufficient")
    );
    assert_eq!(
        scratch_preflight_in(&root, None, u64::MAX / 2),
        Err("recovery_scratch_insufficient")
    );
    // A scratch path that cannot be a directory is unavailable, not full.
    let file = temp.path().join("file");
    std::fs::write(&file, b"x").unwrap();
    assert_eq!(
        scratch_preflight_in(&file.join("scratch"), None, 0),
        Err("recovery_scratch_unavailable")
    );
}

#[test]
fn the_test_cap_overrides_the_environment_on_this_thread_only() {
    TEST_SCRATCH_LIMIT.with(|limit| limit.set(Some(7)));
    assert_eq!(scratch_limit(), Some(7));
    std::thread::spawn(|| assert_ne!(scratch_limit(), Some(7)))
        .join()
        .unwrap();
    TEST_SCRATCH_LIMIT.with(|limit| limit.set(None));
}

#[test]
fn verification_scratch_is_fresh_and_removed_when_it_ends() {
    let temp = tempfile::tempdir().unwrap();
    let (locks, scratch) = (temp.path().join("effects"), temp.path().join("scratch"));
    let guard = Guard::acquire_in("ws-scratch", &locks, &scratch).unwrap();
    // A crashed run left a partial download behind.
    let workspace = scratch.join(hash("ws-scratch"));
    std::fs::create_dir_all(workspace.join(".tmpcrashed")).unwrap();
    std::fs::write(
        workspace.join(".tmpcrashed/remote-verification.tar.gz"),
        b"partial",
    )
    .unwrap();
    let dir = guard.temp().unwrap();
    assert!(dir.path().starts_with(&workspace));
    assert!(
        !workspace.join(".tmpcrashed").exists(),
        "leftovers from a dead run are removed before verifying"
    );
    std::fs::write(dir.path().join("remote-verification.tar.gz"), b"backup").unwrap();
    drop(dir);
    guard.purge().unwrap();
    assert!(!workspace.exists(), "nothing outlives the verification");
    // The scratch directory and locks are private.
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(&scratch).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
    // Only one guard per workspace at a time.
    assert_eq!(
        Guard::acquire_in("ws-scratch", &locks, &scratch)
            .err()
            .map(|e| e.code),
        Some("cloud_workspace_effects_busy")
    );
}

#[test]
fn start_sweep_removes_dead_runs_but_never_a_verification_in_progress() {
    let temp = tempfile::tempdir().unwrap();
    let (effects, scratch) = (temp.path().join("effects"), temp.path().join("scratch"));
    let busy = Guard::acquire_in("ws-busy", &effects, &scratch).unwrap();
    let busy_dir = busy.temp().unwrap();
    std::fs::write(busy_dir.path().join("chunk"), b"in progress").unwrap();
    let dead = scratch.join(hash("ws-dead"));
    std::fs::create_dir_all(dead.join(".tmpold")).unwrap();
    std::fs::write(dead.join(".tmpold/chunk"), b"stale").unwrap();
    // Anything that is not a workspace directory is left alone.
    std::fs::write(scratch.join("README"), b"keep").unwrap();
    std::fs::create_dir_all(scratch.join("not-a-workspace")).unwrap();

    let locks = effects.join("locks");
    // Recently changed scratch may belong to a verification in another
    // worker container (locks are per container): kept.
    assert_eq!(
        sweep_stale_scratch_in(&scratch, &locks, SCRATCH_STALE_AFTER),
        0
    );
    assert!(dead.join(".tmpold/chunk").exists());
    // Once untouched long enough, only the unlocked dead run is removed.
    assert_eq!(
        sweep_stale_scratch_in(&scratch, &locks, std::time::Duration::ZERO),
        1
    );
    assert!(!dead.exists());
    assert!(busy_dir.path().join("chunk").exists());
    assert!(scratch.join("README").exists());
    assert!(scratch.join("not-a-workspace").exists());
    // A missing scratch directory is nothing to sweep.
    assert_eq!(
        sweep_stale_scratch_in(
            &temp.path().join("missing"),
            &effects,
            std::time::Duration::ZERO
        ),
        0
    );
}
