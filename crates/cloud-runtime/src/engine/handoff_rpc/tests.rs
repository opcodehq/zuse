//! A device's chat arriving on this computer: the checkpoint comes from a
//! stand-in object store through signed links, the base from the Git host,
//! and only the handoff held for this exact conversation is received.
use super::*;
use std::path::Path;
use std::sync::Mutex as StdMutex;
use zuse_engine::{EngineCore, EngineProfile, HarnessRegistry};
use zuse_protocol::cloud_handoff::{self as h, cipher};
use zuse_protocol::methods;

const KEY: [u8; 32] = [5; 32];
const HANDOFF: &str = "handoff_device_in";

fn git(dir: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .current_dir(dir)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// Sealed parts served like object storage (GET, no credentials).
async fn storage(parts: Vec<Vec<u8>>) -> String {
    use axum::{Router, extract::Path as AxumPath, http::StatusCode, routing::get};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let parts = Arc::new(parts);
    let app = Router::new().route(
        "/objects/{seq}",
        get(move |AxumPath(seq): AxumPath<usize>| {
            let parts = parts.clone();
            async move { parts.get(seq).cloned().ok_or(StatusCode::NOT_FOUND) }
        }),
    );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    origin
}

fn message(id: &str, role: zuse_doc::MessageRole, text: &str) -> serde_json::Value {
    serde_json::to_value(zuse_doc::SessionMessageEntry {
        id: id.into(),
        role,
        parts: vec![zuse_doc::MessagePart::Text {
            id: format!("{id}-t"),
            text: text.into(),
        }],
        created_at: 1_700_000_000_000,
        device_id: "laptop".into(),
        status: Some(zuse_doc::MessageStatus::Complete),
        continuation_of: None,
        duration_ms: None,
    })
    .unwrap()
}

struct Fake {
    claimed: h::Claimed,
    completed: StdMutex<Vec<(String, String)>>,
}

#[async_trait::async_trait]
impl Records for Fake {
    async fn claim(&self, handoff: &str) -> anyhow::Result<h::Claimed> {
        assert_eq!(handoff, HANDOFF);
        Ok(self.claimed.clone())
    }
    async fn complete(&self, handoff: &str, session: &str) -> anyhow::Result<()> {
        self.completed
            .lock()
            .unwrap()
            .push((handoff.into(), session.into()));
        Ok(())
    }
}

struct World {
    _dir: tempfile::TempDir,
    core: Arc<EngineCore>,
    checkout: std::path::PathBuf,
    fake: Fake,
}

/// The device's checkout (a commit, staged, unstaged and untracked work)
/// captured with its chat, and this computer's new conversation on a
/// clean checkout of the repository.
async fn world(session_in_record: &str) -> World {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let host = root.join("host.git");
    std::fs::create_dir_all(&host).unwrap();
    git(&host, &["init", "--bare", "--quiet", "-b", "main"]);
    let device = root.join("device");
    git(
        root,
        &["clone", "--quiet", host.to_str().unwrap(), "device"],
    );
    std::fs::write(device.join("README.md"), "hello\n").unwrap();
    std::fs::write(device.join(".gitignore"), ".env\n").unwrap();
    git(&device, &["add", "."]);
    git(&device, &["commit", "--quiet", "-m", "Start"]);
    git(&device, &["push", "--quiet", "origin", "main"]);
    let checkout = root.join("repo");
    git(root, &["clone", "--quiet", host.to_str().unwrap(), "repo"]);
    git(&device, &["switch", "--quiet", "-c", "feature"]);
    std::fs::write(device.join("lib.rs"), "fn b() {}\n").unwrap();
    git(&device, &["add", "lib.rs"]);
    git(&device, &["commit", "--quiet", "-m", "Add b"]);
    std::fs::write(device.join("staged.rs"), "staged\n").unwrap();
    git(&device, &["add", "staged.rs"]);
    std::fs::write(device.join("README.md"), "hello\nunstaged\n").unwrap();
    std::fs::write(device.join("notes.txt"), "untracked\n").unwrap();
    std::fs::write(device.join(".env"), "SECRET=1\n").unwrap();
    let conversation = serde_json::json!({
        "version": 2,
        "sourceChatId": "local-chat",
        "title": "Add b",
        "messages": [
            message("ask", zuse_doc::MessageRole::User, "Add b"),
            message("reply", zuse_doc::MessageRole::Assistant, "Added b."),
        ],
        "toolOutputs": {},
        "harnessSession": null,
        "queued": [],
        "interrupted": true,
    });
    let checkpoint = zuse_handoff::v2::capture(&device, conversation, Vec::new()).unwrap();
    let bytes = std::fs::read(checkpoint.file.path()).unwrap();
    let size = bytes.len() as u64;
    let parts: Vec<Vec<u8>> = bytes
        .chunks(h::PART_BYTES as usize)
        .enumerate()
        .map(|(seq, part)| cipher::seal(&KEY, HANDOFF, seq as u64, size, part))
        .collect();
    let origin = storage(parts).await;

    let profile = EngineProfile::legacy_personal(&root.join("data"), "owner");
    let core = Arc::new(
        EngineCore::assemble_with_profile(
            profile,
            Arc::new(HarnessRegistry::new()),
            HarnessId::Codex,
            None,
        )
        .unwrap(),
    );
    core.rpc_service().handle(methods::MUTATE,json!({"op":"createChat","chatId":"session-cloud","deviceId":core.device_id,"cwd":checkout,"config":{"harness":"codex","model":"fixture","sandbox":"workspace-write"}})).await.unwrap();
    let fake = Fake {
        claimed: h::Claimed {
            handoff: h::Handoff {
                handoff_id: HANDOFF.into(),
                workspace_id: "workspace".into(),
                session_id: session_in_record.into(),
                destination_device_id: "cloud:workspace".into(),
                destination_name: h::CLOUD_NAME.into(),
                state: h::State::Restoring,
                size_bytes: Some(size),
                sha256: Some(checkpoint.sha256.clone()),
                source: None,
                local_chat_id: None,
                error: None,
                paused: false,
                created_at: 1,
                updated_at: 1,
                direction: h::Direction::ToCloud,
                source_device_id: Some("laptop".into()),
                source_chat_id: Some("local-chat".into()),
            },
            links: h::Links {
                handoff_id: HANDOFF.into(),
                key: zuse_protocol::cloud_assets::cipher::encode_key(&KEY),
                size_bytes: size,
                sha256: checkpoint.sha256.clone(),
                part_bytes: h::PART_BYTES,
                parts: (0..h::part_count(size))
                    .map(|seq| h::PartLink {
                        seq,
                        url: format!("{origin}/objects/{seq}"),
                    })
                    .collect(),
                expires_at: 0,
            },
            carried: Vec::new(),
            queue_paused: false,
        },
        completed: StdMutex::new(Vec::new()),
    };
    World {
        _dir: dir,
        core,
        checkout,
        fake,
    }
}

use serde_json::json;
use zuse_protocol::HarnessId;

/// A computer whose project checkout is prepared.
fn ready() -> tokio::sync::watch::Receiver<Checkout> {
    tokio::sync::watch::channel(Checkout::Ready).1
}

fn request() -> wire::CloudImportRequest {
    wire::CloudImportRequest {
        handoff_id: HANDOFF.into(),
        chat_id: "session-cloud".into(),
    }
}

#[tokio::test]
async fn a_device_chat_is_restored_imported_and_completed_here() {
    let world = world("session-cloud").await;
    let engine = world.core.rpc_service();
    let received = import(&engine, &world.fake, &mut ready(), &request())
        .await
        .unwrap();
    assert_eq!(received.branch.as_deref(), Some("feature"));
    assert_eq!(
        world.fake.completed.lock().unwrap().as_slice(),
        [(HANDOFF.to_owned(), "session-cloud".to_owned())]
    );
    // The code: the chat's branch with each change as it was; ignored
    // files stayed on the device.
    let checkout = &world.checkout;
    assert_eq!(git(checkout, &["branch", "--show-current"]), "feature");
    assert_eq!(
        git(checkout, &["diff", "--cached", "--name-only"]),
        "staged.rs"
    );
    assert_eq!(git(checkout, &["diff", "--name-only"]), "README.md");
    assert_eq!(
        git(checkout, &["ls-files", "--others", "--exclude-standard"]),
        "notes.txt"
    );
    assert!(!checkout.join(".env").exists());
    // The history and title.
    let chat = world.core.workspace.chat("session-cloud").unwrap().unwrap();
    assert_eq!(chat.title.as_deref(), Some("Add b"));
    let entries = world
        .core
        .doc_host
        .open("session-cloud")
        .unwrap()
        .doc()
        .read_entries()
        .unwrap();
    assert_eq!(entries.len(), 3);
    assert!(entries.iter().all(|e| e.device_id == world.core.device_id));
    // A retried import (the completion was lost) changes nothing.
    import(&engine, &world.fake, &mut ready(), &request())
        .await
        .unwrap();
    assert_eq!(world.fake.completed.lock().unwrap().len(), 2);
    let entries = world
        .core
        .doc_host
        .open("session-cloud")
        .unwrap()
        .doc()
        .read_entries()
        .unwrap();
    assert_eq!(entries.len(), 3);
}

#[tokio::test]
async fn only_the_handoff_held_for_this_conversation_is_received() {
    let world = world("another-session").await;
    let engine = world.core.rpc_service();
    let error = import(&engine, &world.fake, &mut ready(), &request())
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "runtime_handoff_conversation_mismatch");
    assert!(world.fake.completed.lock().unwrap().is_empty());
    // Nothing was touched.
    assert_eq!(git(&world.checkout, &["branch", "--show-current"]), "main");
}

/// Production's failure: a new computer adopts its conversation and serves
/// the import before the repository is cloned into the (still empty)
/// checkout folder. The import waits for preparation instead of failing
/// with "not a Git checkout", and restores once the clone is swapped in.
#[tokio::test]
async fn a_chat_arriving_while_the_checkout_is_still_being_cloned_waits_for_it() {
    let world = world("session-cloud").await;
    let engine = world.core.rpc_service();
    let staged = world.checkout.with_file_name("staged-repo");
    std::fs::rename(&world.checkout, &staged).unwrap();
    std::fs::create_dir(&world.checkout).unwrap();
    let (state, mut checkout) = tokio::sync::watch::channel(Checkout::Preparing);
    let folder = world.checkout.clone();
    let preparation = tokio::spawn(async move {
        // Longer than the engine's own wait for a folder to become a
        // checkout: only the preparation gate keeps the import alive.
        tokio::time::sleep(Duration::from_secs(3)).await;
        std::fs::remove_dir(&folder).unwrap();
        std::fs::rename(&staged, &folder).unwrap();
        state.send_replace(Checkout::Ready);
    });
    let received = import(&engine, &world.fake, &mut checkout, &request())
        .await
        .unwrap();
    preparation.await.unwrap();
    assert_eq!(received.branch.as_deref(), Some("feature"));
    assert_eq!(
        git(&world.checkout, &["branch", "--show-current"]),
        "feature"
    );
    assert_eq!(
        world.fake.completed.lock().unwrap().as_slice(),
        [(HANDOFF.to_owned(), "session-cloud".to_owned())]
    );
}

#[tokio::test]
async fn a_checkout_that_fails_to_prepare_fails_the_import_with_the_reason() {
    let world = world("session-cloud").await;
    let engine = world.core.rpc_service();
    let (state, mut checkout) = tokio::sync::watch::channel(Checkout::Preparing);
    state.send_replace(Checkout::Failed("runtime_repository_command_failed".into()));
    let error = import(&engine, &world.fake, &mut checkout, &request())
        .await
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("couldn't prepare the project's checkout"),
        "{error}"
    );
    assert!(
        error.contains("runtime_repository_command_failed"),
        "{error}"
    );
    assert!(world.fake.completed.lock().unwrap().is_empty());
    // Still preparing past the wait: a clear "try again", not a Git error.
    let (_state, mut checkout) = tokio::sync::watch::channel(Checkout::Preparing);
    let error = import_within(
        &engine,
        &world.fake,
        &mut checkout,
        &request(),
        Duration::from_millis(50),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(error.contains("still preparing"), "{error}");
}
