//! Integrated regressions for local-first profile privacy and lifecycle boundaries.

use std::path::Path;
use std::sync::Arc;

use zuse_engine::{
    Engine, EngineConfig, EngineCore, EngineProfile, HarnessId, ProfileWorkspace, default_registry,
};

fn config(
    data_dir: &Path,
    edge_url: String,
    workos_client_id: Option<&str>,
    edge_token: Option<&str>,
) -> EngineConfig {
    EngineConfig {
        data_dir: data_dir.to_path_buf(),
        edge_url,
        edge_token: edge_token.map(str::to_string),
        ipc_port: 0,
        default_harness: HarnessId::Mock,
        org_id: None,
        workos_client_id: workos_client_id.map(str::to_string),
    }
}

fn assemble(profile: EngineProfile) -> EngineCore {
    EngineCore::assemble_with_profile(profile, Arc::new(default_registry()), HarnessId::Mock, None)
        .expect("assemble profile")
}

async fn shutdown(core: EngineCore) {
    core.shutdown().await;
    drop(core);
}

#[tokio::test]
async fn local_and_organization_workspaces_remain_isolated_across_restarts() {
    let dir = tempfile::tempdir().expect("tempdir");
    let local_profile = EngineProfile::local(dir.path()).expect("local profile");
    let local_user_id = local_profile.user_id().to_string();
    let local_profile_file = dir.path().join("local-profile.json");
    let local_profile_bytes = std::fs::read(&local_profile_file).expect("local profile file");

    let local_upload = {
        let core = assemble(local_profile.clone());
        let device_id = core.device_id.clone();
        core.workspace
            .create_space(
                "local-space",
                &device_id,
                "/private/local-project",
                Some("Private project".into()),
                false,
            )
            .expect("create local space");
        core.workspace
            .create_chat("local-chat", Some("local-space"), None, None, None)
            .expect("create local chat");
        core.workspace
            .rename_chat("local-chat", "Private local session")
            .expect("name local chat");
        core.doc_host
            .open("local-chat")
            .expect("open local chat doc")
            .write_user_message("local-message", "Private local transcript", 1)
            .expect("write local transcript");
        core.uploads
            .append("local-upload", "cHJpdmF0ZQ==", Some(0))
            .expect("stage local upload");
        let upload = core
            .uploads
            .commit("local-upload", "private.png")
            .expect("commit local upload");
        assert!(Path::new(&upload).starts_with(local_profile.uploads_root()));
        shutdown(core).await;
        (device_id, upload)
    };

    let synced_profile = EngineProfile::new(
        dir.path(),
        ProfileWorkspace::Organization("cloud-org".into()),
        "cloud-membership",
        "cloud-user",
    );
    {
        let core = assemble(synced_profile.clone());
        assert_eq!(core.device_id, local_upload.0, "device identity is global");
        assert!(
            core.workspace
                .chat("local-chat")
                .expect("read synced chats")
                .is_none(),
            "the synced profile must not expose local chats"
        );
        assert_eq!(core.uploads.dir(), synced_profile.uploads_root());
        let error = core
            .uploads
            .read_chunk(&local_upload.1, 0, &[])
            .expect_err("synced upload jail must reject a local-profile path");
        assert!(
            error.to_string().contains("outside the upload cache"),
            "unexpected jail error: {error}"
        );

        core.workspace
            .create_space(
                "synced-space",
                &core.device_id,
                "/shared/cloud-project",
                None,
                false,
            )
            .expect("create synced space");
        core.workspace
            .create_chat("synced-chat", Some("synced-space"), None, None, None)
            .expect("create synced chat");
        shutdown(core).await;
    }

    let reopened_profile = EngineProfile::local(dir.path()).expect("reopen local profile");
    assert_eq!(reopened_profile.user_id(), local_user_id);
    assert_eq!(
        std::fs::read(&local_profile_file).expect("re-read local profile"),
        local_profile_bytes,
        "reopening local must not rotate or rewrite its identity"
    );
    {
        let core = assemble(reopened_profile);
        assert_eq!(core.device_id, local_upload.0);
        let chat = core
            .workspace
            .chat("local-chat")
            .expect("read local chat")
            .expect("local chat survived restart");
        assert_eq!(chat.title.as_deref(), Some("Private local session"));
        assert_eq!(chat.cwd.as_deref(), Some("/private/local-project"));
        let transcript = core
            .doc_host
            .open("local-chat")
            .expect("reopen local chat doc")
            .doc()
            .read_entries()
            .expect("read local transcript");
        assert_eq!(transcript.len(), 1);
        assert_eq!(transcript[0].id, "local-message");
        assert!(
            core.workspace
                .chat("synced-chat")
                .expect("read local chats")
                .is_none(),
            "the local profile must not expose synced chats"
        );
        assert_eq!(
            core.uploads
                .read_chunk(&local_upload.1, 0, &[])
                .expect("local profile can read its upload")
                .data,
            "cHJpdmF0ZQ=="
        );
        shutdown(core).await;
    }
}

#[tokio::test]
async fn personal_workspaces_isolate_uploads_and_assign_the_legacy_cache_once() {
    let dir = tempfile::tempdir().expect("tempdir");
    let legacy_root = dir.path().join("uploads");
    std::fs::create_dir(&legacy_root).expect("legacy uploads root");
    let legacy_upload = legacy_root.join("legacy.png");
    std::fs::write(&legacy_upload, b"legacy").expect("legacy attachment");

    let first_profile = EngineProfile::legacy_personal(dir.path(), "user-a");
    let first_upload = {
        let core = assemble(first_profile.clone());
        assert_eq!(core.uploads.dir(), first_profile.uploads_root());
        assert_eq!(
            core.uploads
                .read_chunk(legacy_upload.to_str().unwrap(), 0, &[])
                .expect("legacy owner can read the compatibility cache")
                .data,
            "bGVnYWN5"
        );
        core.uploads
            .append("shared-upload", "YWNjb3VudC1h", Some(0))
            .expect("stage first account upload");
        let upload = core
            .uploads
            .commit("shared-upload", "image.png")
            .expect("commit first account upload");
        assert!(Path::new(&upload).starts_with(first_profile.uploads_root()));
        shutdown(core).await;
        upload
    };

    let second_profile = EngineProfile::legacy_personal(dir.path(), "user-b");
    let second_upload = {
        let core = assemble(second_profile.clone());
        assert_eq!(core.uploads.dir(), second_profile.uploads_root());
        assert_ne!(core.uploads.dir(), first_profile.uploads_root());
        for path in [legacy_upload.to_str().unwrap(), &first_upload] {
            let error = core
                .uploads
                .read_chunk(path, 0, &[])
                .expect_err("another account must not read the attachment");
            assert!(error.to_string().contains("outside the upload cache"));
        }
        core.uploads
            .append("shared-upload", "YWNjb3VudC1i", Some(0))
            .expect("stage second account upload with the same id");
        let upload = core
            .uploads
            .commit("shared-upload", "image.png")
            .expect("commit second account upload with the same name");
        assert!(Path::new(&upload).starts_with(second_profile.uploads_root()));
        assert_ne!(upload, first_upload);
        shutdown(core).await;
        upload
    };

    let core = assemble(first_profile);
    assert_eq!(
        core.uploads
            .read_chunk(&first_upload, 0, &[])
            .expect("first account can reopen its scoped upload")
            .data,
        "YWNjb3VudC1h"
    );
    assert_eq!(
        core.uploads
            .read_chunk(legacy_upload.to_str().unwrap(), 0, &[])
            .expect("legacy ownership survives account switches")
            .data,
        "bGVnYWN5"
    );
    let error = core
        .uploads
        .read_chunk(&second_upload, 0, &[])
        .expect_err("first account must not read the second account upload");
    assert!(error.to_string().contains("outside the upload cache"));
    shutdown(core).await;
}

const OWNER: &str = "user_01OWNER";
const ORG: &str = "org_01M9GMYCKWQNVATTFP77NH14GJ";
const MEMBERSHIP: &str = "om_01MEMBER";

/// Write a chat with one transcript entry into a workspace folder, then move
/// the folder to `old`, where an older build kept it.
async fn seed_old_folder(old: &Path, chat: &str, text: &str) {
    seed_old_folder_in(old, None, chat, text).await
}

/// Like [`seed_old_folder`], for an organization membership's folder, whose
/// chats carry their creator's membership.
async fn seed_old_folder_in(old: &Path, org: Option<&str>, chat: &str, text: &str) {
    let scratch = tempfile::tempdir().expect("scratch");
    let profile = match org {
        Some(org) => EngineProfile::new(
            scratch.path(),
            ProfileWorkspace::Organization(org.into()),
            MEMBERSHIP,
            OWNER,
        ),
        None => EngineProfile::local(scratch.path()).expect("scratch profile"),
    };
    let core = assemble(profile.clone());
    core.workspace
        .create_chat(chat, None, Some(&core.device_id), None, None)
        .expect("create chat");
    core.doc_host
        .open(chat)
        .expect("open chat doc")
        .write_user_message(&format!("{chat}-message"), text, 1)
        .expect("write transcript");
    shutdown(core).await;
    std::fs::create_dir_all(old.parent().unwrap()).unwrap();
    std::fs::rename(profile.store_root(), old).expect("place old folder");
}

fn transcript(core: &EngineCore, chat: &str) -> Option<String> {
    core.workspace.chat(chat).expect("read chats")?;
    let entries = core
        .doc_host
        .open(chat)
        .expect("open chat doc")
        .doc()
        .read_entries()
        .expect("read transcript");
    Some(entries.first()?.id.clone())
}

fn sign_in_owner(root: &Path) {
    let account = root.join("account");
    std::fs::create_dir_all(&account).unwrap();
    std::fs::write(
        account.join("session.json"),
        format!(r#"{{"refreshToken":"refresh-owner","user":{{"id":"{OWNER}","email":"owner@example.test","name":null}}}}"#),
    )
    .unwrap();
    std::fs::write(
        account.join("workspaces.json"),
        format!(r#"{{"{OWNER}":"{ORG}"}}"#),
    )
    .unwrap();
    std::fs::write(
        account.join("workspace-memberships.json"),
        format!(r#"{{"{OWNER}":{{"{ORG}":"{MEMBERSHIP}"}}}}"#),
    )
    .unwrap();
}

#[tokio::test]
async fn the_owners_layout_moves_into_workspace_folders_and_every_chat_stays_reachable() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let old_desktop = root.join("orgs/dev-org/dev-user");
    let old_team = root.join(format!("orgs/{ORG}/{OWNER}/memberships/{MEMBERSHIP}"));
    seed_old_folder(&old_desktop, "desktop-chat", "From the desktop").await;
    seed_old_folder_in(&old_team, Some(ORG), "team-chat", "From the team").await;
    sign_in_owner(root);

    let config = config(root, "http://127.0.0.1:1".into(), None, None);
    let selected = Engine::resolve_profile(&config).expect("resolve selection");
    let team = root.join(format!("workspaces/org_{ORG}/{MEMBERSHIP}"));
    assert_eq!(selected.store_root(), team);
    assert_eq!(selected.org_id(), ORG);
    {
        let core = assemble(selected.clone());
        assert_eq!(
            transcript(&core, "team-chat").as_deref(),
            Some("team-chat-message")
        );
        assert!(transcript(&core, "desktop-chat").is_none());
        shutdown(core).await;
    }
    let personal = EngineProfile::legacy_personal(root, OWNER);
    assert_eq!(
        personal.store_root(),
        root.join(format!("workspaces/personal/{OWNER}"))
    );
    {
        let core = assemble(personal.clone());
        assert_eq!(
            transcript(&core, "desktop-chat").as_deref(),
            Some("desktop-chat-message")
        );
        assert!(transcript(&core, "team-chat").is_none());
        shutdown(core).await;
    }
    // Pointers at the old paths name the new folders.
    assert_eq!(
        zuse_engine::workspace_folders::pointer_target(&old_desktop),
        Some(personal.store_root().to_path_buf())
    );
    assert_eq!(
        zuse_engine::workspace_folders::pointer_target(&old_team),
        Some(team.clone())
    );
    // A second boot changes nothing.
    assert_eq!(
        Engine::resolve_profile(&config).expect("second boot"),
        selected
    );
    assert!(
        zuse_engine::workspace_folders::move_legacy_folders(root, Some(OWNER))
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn signed_out_boot_keeps_the_serve_profile_and_the_desktop_folder() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let old_desktop = root.join("orgs/dev-org/dev-user");
    seed_old_folder(&old_desktop, "desktop-chat", "From the desktop").await;
    seed_old_folder(&root.join("profiles/local"), "serve-chat", "From serve").await;

    let config = config(root, "http://127.0.0.1:1".into(), None, None);
    let local = Engine::resolve_profile(&config).expect("resolve signed out");
    assert_eq!(local.store_root(), root.join("workspaces/local/local"));
    {
        let core = assemble(local);
        assert_eq!(
            transcript(&core, "serve-chat").as_deref(),
            Some("serve-chat-message")
        );
        assert!(transcript(&core, "desktop-chat").is_none());
        shutdown(core).await;
    }
    assert!(std::fs::symlink_metadata(&old_desktop).unwrap().is_dir());

    // The first account to open its personal workspace adopts the desktop folder.
    zuse_engine::workspace_folders::move_legacy_folders(root, Some(OWNER)).unwrap();
    let core = assemble(EngineProfile::legacy_personal(root, OWNER));
    assert_eq!(
        transcript(&core, "desktop-chat").as_deref(),
        Some("desktop-chat-message")
    );
    shutdown(core).await;
}
