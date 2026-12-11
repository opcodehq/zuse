use super::*;

const ORG: &str = "org_01M9GMYCKWQNVATTFP77NH14GJ";
const USER: &str = "user_01OWNER";
const MEMBERSHIP: &str = "om_01MEMBER";

/// The owner's real layout: the desktop's `orgs/dev-org/dev-user`, one
/// organization membership, and the account's selection files.
fn owner_layout(root: &Path, with_serve_profile: bool) {
    let desktop = root.join("orgs/dev-org/dev-user");
    std::fs::create_dir_all(desktop.join("journals")).unwrap();
    std::fs::write(desktop.join("docs.sqlite"), b"desktop chats").unwrap();
    std::fs::write(desktop.join("journals/chat-1.jsonl"), b"desktop journal").unwrap();
    let membership = root.join(format!("orgs/{ORG}/{USER}/memberships/{MEMBERSHIP}"));
    std::fs::create_dir_all(&membership).unwrap();
    std::fs::write(membership.join("docs.sqlite"), b"team chats").unwrap();
    std::fs::create_dir_all(root.join("account")).unwrap();
    std::fs::write(
        root.join("account/workspaces.json"),
        format!(r#"{{"{USER}":"{ORG}"}}"#),
    )
    .unwrap();
    std::fs::write(
        root.join("account/workspace-memberships.json"),
        format!(r#"{{"{USER}":{{"{ORG}":"{MEMBERSHIP}"}}}}"#),
    )
    .unwrap();
    if with_serve_profile {
        let serve = root.join("profiles/local");
        std::fs::create_dir_all(&serve).unwrap();
        std::fs::write(serve.join("docs.sqlite"), b"serve chats").unwrap();
    }
}

fn read(path: &Path) -> String {
    String::from_utf8(std::fs::read(path).unwrap()).unwrap()
}

#[test]
fn signed_in_owner_layout_moves_into_workspace_folders_once() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    owner_layout(root, false);

    let moved = move_legacy_folders(root, Some(USER)).unwrap();
    assert_eq!(moved.len(), 2);

    let personal = root.join(format!("workspaces/personal/{USER}"));
    assert_eq!(read(&personal.join("docs.sqlite")), "desktop chats");
    assert_eq!(
        read(&personal.join("journals/chat-1.jsonl")),
        "desktop journal"
    );
    let team = root.join(format!("workspaces/org_{ORG}/{MEMBERSHIP}"));
    assert_eq!(read(&team.join("docs.sqlite")), "team chats");

    // Each old path names its new location, and still reads through.
    let old_desktop = root.join("orgs/dev-org/dev-user");
    assert_eq!(pointer_target(&old_desktop), Some(personal.clone()));
    let old_team = root.join(format!("orgs/{ORG}/{USER}/memberships/{MEMBERSHIP}"));
    assert_eq!(pointer_target(&old_team), Some(team.clone()));
    #[cfg(unix)]
    assert_eq!(read(&old_desktop.join("docs.sqlite")), "desktop chats");
    assert!(root.join("workspaces").join(MARKER_FILE).exists());
    // The selection files are untouched.
    assert!(read(&root.join("account/workspaces.json")).contains(ORG));

    // A second boot is a no-op.
    assert!(move_legacy_folders(root, Some(USER)).unwrap().is_empty());
    assert!(move_legacy_folders(root, None).unwrap().is_empty());
    assert_eq!(read(&personal.join("docs.sqlite")), "desktop chats");
}

#[test]
fn serve_profile_and_desktop_folder_are_both_kept() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    owner_layout(root, true);

    // Signed out at the first boot: local mode gets `profiles/local`, and the
    // desktop folder waits for the first account's personal workspace.
    let moved = move_legacy_folders(root, None).unwrap();
    assert_eq!(moved.len(), 2);
    let local = root.join("workspaces/local/local");
    assert_eq!(read(&local.join("docs.sqlite")), "serve chats");
    assert_eq!(pointer_target(&root.join("profiles/local")), Some(local));
    let desktop = root.join("orgs/dev-org/dev-user");
    assert!(std::fs::symlink_metadata(&desktop).unwrap().is_dir());
    assert_eq!(read(&desktop.join("docs.sqlite")), "desktop chats");

    // Signing in later adopts it; the boot pass itself never runs again.
    let moved = move_legacy_folders(root, Some(USER)).unwrap();
    assert_eq!(moved.len(), 1);
    let personal = root.join(format!("workspaces/personal/{USER}"));
    assert_eq!(read(&personal.join("docs.sqlite")), "desktop chats");
    assert_eq!(pointer_target(&desktop), Some(personal));
    assert!(
        adopt_legacy_desktop_folder(root, "user_other")
            .unwrap()
            .is_none()
    );
}

#[test]
fn signed_out_desktop_folder_becomes_the_local_workspace() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    owner_layout(root, false);

    move_legacy_folders(root, None).unwrap();
    let local = root.join("workspaces/local/local");
    assert_eq!(read(&local.join("docs.sqlite")), "desktop chats");
    assert_eq!(
        pointer_target(&root.join("orgs/dev-org/dev-user")),
        Some(local)
    );
    // Nothing left for an account to adopt.
    assert!(adopt_legacy_desktop_folder(root, USER).unwrap().is_none());
    assert!(!root.join(format!("workspaces/personal/{USER}")).exists());
}

#[test]
fn existing_workspace_folders_are_never_overwritten() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    owner_layout(root, false);
    let team = root.join(format!("workspaces/org_{ORG}/{MEMBERSHIP}"));
    std::fs::create_dir_all(&team).unwrap();
    std::fs::write(team.join("docs.sqlite"), b"newer team chats").unwrap();

    move_legacy_folders(root, Some(USER)).unwrap();
    assert_eq!(read(&team.join("docs.sqlite")), "newer team chats");
    let old_team = root.join(format!("orgs/{ORG}/{USER}/memberships/{MEMBERSHIP}"));
    assert_eq!(read(&old_team.join("docs.sqlite")), "team chats");
}

#[test]
fn a_fresh_install_has_nothing_to_move() {
    let root = tempfile::tempdir().unwrap();
    assert!(move_legacy_folders(root.path(), None).unwrap().is_empty());
    assert!(root.path().join("workspaces").join(MARKER_FILE).exists());
}

#[test]
fn cloud_folder_migration_preserves_the_store_and_repeats_safely() {
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("orgs/computer/account");
    std::fs::create_dir_all(old.join("journals")).unwrap();
    std::fs::write(old.join("docs.sqlite3"), b"retained database").unwrap();
    std::fs::write(old.join("journals/turn.jsonl"), b"retained turn").unwrap();
    move_legacy_cloud_folder(dir.path(), "computer", "account").unwrap();
    let profile = crate::EngineProfile::legacy_personal(dir.path(), "account");
    assert_eq!(
        read(&profile.store_root().join("docs.sqlite3")),
        "retained database"
    );
    assert_eq!(
        read(&profile.store_root().join("journals/turn.jsonl")),
        "retained turn"
    );
    move_legacy_cloud_folder(dir.path(), "computer", "account").unwrap();
    assert_eq!(
        read(&profile.store_root().join("docs.sqlite3")),
        "retained database"
    );
}

#[test]
fn cloud_folder_migration_refuses_to_replace_an_existing_store() {
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("orgs/computer/account");
    let profile = crate::EngineProfile::legacy_personal(dir.path(), "account");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::create_dir_all(profile.store_root()).unwrap();
    std::fs::write(old.join("docs.sqlite3"), b"old database").unwrap();
    std::fs::write(
        profile.store_root().join("docs.sqlite3"),
        b"current database",
    )
    .unwrap();
    assert!(move_legacy_cloud_folder(dir.path(), "computer", "account").is_err());
    assert_eq!(read(&old.join("docs.sqlite3")), "old database");
    assert_eq!(
        read(&profile.store_root().join("docs.sqlite3")),
        "current database"
    );
}
