//! End-to-end coverage for the workspace file RPC surface over the real
//! in-memory transport.

use std::path::Path;
use std::sync::Arc;

use zuse_engine::{EngineCore, HarnessRegistry};
use zuse_protocol::WorkspaceDirectoryPage;
use zuse_rpc::methods;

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
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

async fn init_repo(path: &Path) {
    std::fs::create_dir_all(path.join("src/nested")).expect("repo tree");
    git(path, &["init", "-b", "main"]).await;
    std::fs::write(path.join("README.md"), "hello\n").expect("readme");
    std::fs::write(path.join("src/lib.rs"), "pub fn answer() -> u8 { 42 }\n").expect("source");
    std::fs::write(path.join("src/nested/mod.rs"), "pub mod child;\n").expect("nested source");
    git(path, &["add", "."]).await;
    git(path, &["commit", "-m", "initial"]).await;
}

fn assemble(data_dir: &Path, device_id: &str) -> EngineCore {
    std::fs::create_dir_all(data_dir).expect("data dir");
    std::fs::write(data_dir.join("device-id"), device_id).expect("device id");
    EngineCore::assemble(
        data_dir,
        Arc::new(HarnessRegistry::new()),
        zuse_protocol::HarnessId::Mock,
        None,
    )
    .expect("engine assembles")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn projectless_files_stay_inside_a_chat_directory_within_a_git_repo() {
    let temp = tempfile::tempdir().expect("tempdir");
    let repo = temp.path().join("repo");
    init_repo(&repo).await;
    let core = assemble(&temp.path().join("data"), "device-projectless-git");
    core.workspace
        .create_chat(
            "chat-projectless",
            None,
            Some(&core.device_id),
            None,
            Some(repo.join("src").to_string_lossy().into_owned()),
        )
        .expect("projectless chat in a repo");
    let client = zuse_rpc::memory_client(core.rpc_service());

    let root: WorkspaceDirectoryPage = serde_json::from_value(
        client
            .call(
                methods::LIST_WORKSPACE_DIRECTORY,
                serde_json::json!({ "chatId": "chat-projectless" }),
            )
            .await
            .expect("list chat directory"),
    )
    .expect("typed root");
    assert!(root.entries.iter().any(|entry| entry.path == "lib.rs"));
    assert!(!root.entries.iter().any(|entry| entry.path == "README.md"));
    assert!(
        client
            .call(
                methods::READ_WORKSPACE_FILE,
                serde_json::json!({ "chatId": "chat-projectless", "path": "../README.md" }),
            )
            .await
            .is_err()
    );
    core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn write_rejects_changed_checkout_even_when_contents_match() {
    let temp = tempfile::tempdir().expect("tempdir");
    let repo = temp.path().join("repo");
    let worktree = temp.path().join("worktree");
    init_repo(&repo).await;
    git(
        &repo,
        &["worktree", "add", "-b", "other", worktree.to_str().unwrap()],
    )
    .await;
    let core = assemble(&temp.path().join("data"), "device-files");
    core.workspace
        .create_space(
            "space-files",
            &core.device_id,
            repo.to_str().unwrap(),
            None,
            true,
        )
        .unwrap();
    core.workspace
        .create_chat("chat-files", Some("space-files"), None, None, None)
        .unwrap();
    let client = zuse_rpc::memory_client(core.rpc_service());
    let read = client
        .call(
            methods::READ_WORKSPACE_FILE,
            serde_json::json!({
                "chatId": "chat-files", "path": "README.md"
            }),
        )
        .await
        .unwrap();
    assert!(!read["checkoutId"].as_str().unwrap().is_empty());
    core.workspace
        .set_chat_cwd("chat-files", worktree.to_str().unwrap())
        .unwrap();
    let other = client
        .call(
            methods::READ_WORKSPACE_FILE,
            serde_json::json!({
                "chatId": "chat-files", "path": "README.md"
            }),
        )
        .await
        .unwrap();
    assert_eq!(read["contentHash"], other["contentHash"]);
    assert_ne!(read["checkoutId"], other["checkoutId"]);
    let mut request = serde_json::json!({
        "chatId": "chat-files", "path": "README.md", "text": "pending original edit\n",
        "expectedContentHash": read["contentHash"], "expectedCheckoutId": read["checkoutId"],
        "encoding": "utf8", "lineEnding": "lf"
    });
    let error = client
        .call(methods::WRITE_WORKSPACE_FILE, request.clone())
        .await
        .unwrap_err();
    assert!(error.to_string().contains("Workspace changed"), "{error}");
    request
        .as_object_mut()
        .unwrap()
        .remove("expectedCheckoutId");
    assert!(
        client
            .call(methods::WRITE_WORKSPACE_FILE, request.clone())
            .await
            .is_err()
    );
    assert_eq!(
        std::fs::read_to_string(repo.join("README.md")).unwrap(),
        "hello\n"
    );
    assert_eq!(
        std::fs::read_to_string(worktree.join("README.md")).unwrap(),
        "hello\n"
    );
    // Returning to the original checkout allows the preserved edit to be saved.
    core.workspace
        .set_chat_cwd("chat-files", repo.to_str().unwrap())
        .unwrap();
    request["expectedCheckoutId"] = read["checkoutId"].clone();
    let written = client
        .call(methods::WRITE_WORKSPACE_FILE, request)
        .await
        .unwrap();
    assert_eq!(written["status"], "written");
    assert_eq!(
        std::fs::read_to_string(repo.join("README.md")).unwrap(),
        "pending original edit\n"
    );
    assert_eq!(
        std::fs::read_to_string(worktree.join("README.md")).unwrap(),
        "hello\n"
    );
}
