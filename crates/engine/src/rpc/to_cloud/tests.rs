//! Two engines and a stand-in API: this computer's engine captures its chat
//! and PUTs sealed parts to a stand-in object store, and a cloud computer's
//! engine downloads them, restores the code and imports the chat.
use super::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use zuse_protocol::{ChatConfig, HarnessId};

const WORKSPACE: &str = "workspace-new";
const SESSION: &str = "session-cloud";
const HANDOFF: &str = "handoff_to_cloud";
const KEY: [u8; 32] = [9; 32];
const REQUEST: &str = "5d0b8c62-8a7e-4bb4-9a51-0b8a1f2c3d4e";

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

fn lines(text: String) -> Vec<String> {
    text.lines().map(str::to_owned).collect()
}

type Objects = Arc<Mutex<BTreeMap<u64, Vec<u8>>>>;

/// Object storage: PUT and GET of sealed parts, no credentials.
async fn storage(objects: Objects) -> String {
    use axum::{Router, body::Bytes, extract::Path as AxumPath, http::StatusCode, routing::get};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let read = objects.clone();
    let app = Router::new().route(
        "/objects/{seq}",
        get(move |AxumPath(seq): AxumPath<u64>| {
            let objects = read.clone();
            async move {
                match objects.lock().unwrap().get(&seq) {
                    Some(bytes) => Ok(bytes.clone()),
                    None => Err(StatusCode::NOT_FOUND),
                }
            }
        })
        .put(move |AxumPath(seq): AxumPath<u64>, body: Bytes| {
            let objects = objects.clone();
            async move {
                objects.lock().unwrap().insert(seq, body.to_vec());
                StatusCode::OK
            }
        }),
    );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    origin
}

/// The API and the cloud computer: the computer's engine imports for real.
struct Fake {
    computer: Arc<EngineRpc>,
    origin: String,
    objects: Objects,
    handoff: Mutex<Option<api::Handoff>>,
    created: Mutex<Option<serde_json::Value>>,
    started: Mutex<Option<serde_json::Value>>,
    failed: Mutex<Option<String>>,
    commands: Mutex<Vec<serde_json::Value>>,
    named: Mutex<Vec<(String, String)>>,
    discarded: Mutex<Vec<(String, String)>>,
}

impl Fake {
    fn links(&self, size: u64, sha256: &str) -> api::Links {
        api::Links {
            handoff_id: HANDOFF.into(),
            key: zuse_protocol::cloud_assets::cipher::encode_key(&KEY),
            size_bytes: size,
            sha256: sha256.into(),
            part_bytes: api::PART_BYTES,
            parts: (0..api::part_count(size))
                .map(|seq| api::PartLink {
                    seq,
                    url: format!("{}/objects/{seq}", self.origin),
                })
                .collect(),
            expires_at: 0,
        }
    }
    fn state(&self) -> Option<State> {
        self.handoff.lock().unwrap().as_ref().map(|h| h.state)
    }
}

#[async_trait::async_trait]
impl ToCloud for Fake {
    async fn create_computer(
        &self,
        create: &zuse_protocol::cloud::CloudWorkspaceCreateRequest,
    ) -> anyhow::Result<(String, String)> {
        *self.created.lock().unwrap() = Some(serde_json::to_value(create).unwrap());
        Ok((WORKSPACE.into(), SESSION.into()))
    }
    async fn start(
        &self,
        workspace: &str,
        request: &api::CreateToCloud,
    ) -> anyhow::Result<api::Started> {
        assert_eq!(workspace, WORKSPACE);
        *self.started.lock().unwrap() = Some(serde_json::to_value(request).unwrap());
        let handoff = api::Handoff {
            handoff_id: HANDOFF.into(),
            workspace_id: WORKSPACE.into(),
            session_id: request.session_id.clone(),
            destination_device_id: format!("cloud:{WORKSPACE}"),
            destination_name: api::CLOUD_NAME.into(),
            state: State::Uploading,
            size_bytes: Some(request.size_bytes),
            sha256: Some(request.sha256.clone()),
            source: Some(request.source.clone()),
            local_chat_id: None,
            error: None,
            paused: false,
            created_at: 1,
            updated_at: 1,
            direction: api::Direction::ToCloud,
            source_device_id: Some(request.source_device_id.clone()),
            source_chat_id: Some(request.source_chat_id.clone()),
        };
        *self.handoff.lock().unwrap() = Some(handoff.clone());
        Ok(api::Started {
            links: self.links(request.size_bytes, &request.sha256),
            handoff,
        })
    }
    async fn commit(&self, _: &str) -> anyhow::Result<api::Handoff> {
        let mut guard = self.handoff.lock().unwrap();
        let handoff = guard.as_mut().unwrap();
        let size = handoff.size_bytes.unwrap();
        let objects = self.objects.lock().unwrap();
        for seq in 0..api::part_count(size) {
            anyhow::ensure!(
                objects.get(&seq).map(|p| p.len() as u64)
                    == Some(api::part_len(size, seq) + api::PART_TAG_BYTES),
                "{}",
                api::INCOMPLETE
            );
        }
        handoff.state = State::Uploaded;
        Ok(handoff.clone())
    }
    async fn import(&self, workspace: &str, handoff: &api::Handoff) -> anyhow::Result<()> {
        assert_eq!(workspace, WORKSPACE);
        // The computer claims, receives and completes.
        let links = self.links(
            handoff.size_bytes.unwrap(),
            handoff.sha256.as_deref().unwrap(),
        );
        self.handoff.lock().unwrap().as_mut().unwrap().state = State::Restoring;
        let result = self
            .computer
            .receive_moved_chat(&handoff.session_id, &links)
            .await;
        let mut guard = self.handoff.lock().unwrap();
        let row = guard.as_mut().unwrap();
        match result {
            Ok(_) => {
                row.state = State::Completed;
                row.local_chat_id = Some(handoff.session_id.clone());
                // Delivered: the parts leave storage.
                self.objects.lock().unwrap().clear();
            }
            Err(error) => {
                row.state = State::Failed;
                row.error = Some(error.to_string());
            }
        }
        Ok(())
    }
    async fn get(&self, _: &str) -> anyhow::Result<api::Handoff> {
        Ok(self.handoff.lock().unwrap().clone().unwrap())
    }
    async fn fail(&self, _: &str, reason: &str) -> anyhow::Result<()> {
        *self.failed.lock().unwrap() = Some(reason.into());
        if let Some(row) = self.handoff.lock().unwrap().as_mut()
            && !row.state.finished()
        {
            row.state = State::Failed;
        }
        Ok(())
    }
    async fn name_computer(&self, workspace: &str, title: &str) -> anyhow::Result<()> {
        self.named
            .lock()
            .unwrap()
            .push((workspace.into(), title.into()));
        Ok(())
    }
    async fn discard_computer(&self, workspace: &str, command: &str) -> anyhow::Result<()> {
        self.discarded
            .lock()
            .unwrap()
            .push((workspace.into(), command.into()));
        Ok(())
    }
    async fn command(&self, workspace: &str, request: commands::Request) -> anyhow::Result<()> {
        assert_eq!(workspace, WORKSPACE);
        self.commands
            .lock()
            .unwrap()
            .push(serde_json::to_value(request).unwrap());
        Ok(())
    }
}

fn engine(root: &Path) -> crate::EngineCore {
    crate::EngineCore::assemble_with_profile(
        crate::EngineProfile::local(root).unwrap(),
        Arc::new(crate::registry::HarnessRegistry::new()),
        HarnessId::Mock,
        None,
    )
    .unwrap()
}

fn config() -> ChatConfig {
    ChatConfig {
        plan: false,
        harness: HarnessId::Mock,
        model: None,
        reasoning: None,
        model_options: Default::default(),
        sandbox: zuse_protocol::SandboxLevel::WorkspaceWrite,
    }
}

struct World {
    _temporary: tempfile::TempDir,
    device: crate::EngineCore,
    computer: crate::EngineCore,
    fake: Arc<Fake>,
    local: PathBuf,
    checkout: PathBuf,
    base: String,
}

/// A repository on a stand-in Git host; this computer's clone of it with a
/// local commit and every kind of change, and a chat there; a cloud
/// computer whose new conversation has a clean checkout of the host's main.
async fn world() -> World {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().to_path_buf();
    let host = root.join("host/acme/app.git");
    std::fs::create_dir_all(&host).unwrap();
    git(&host, &["init", "--bare", "--quiet", "-b", "main"]);
    let seed = root.join("seed");
    git(&root, &["clone", "--quiet", host.to_str().unwrap(), "seed"]);
    std::fs::write(seed.join("README.md"), "hello\n").unwrap();
    std::fs::write(seed.join(".gitignore"), "target/\n.env\n").unwrap();
    std::fs::write(seed.join("lib.rs"), "fn a() {}\n").unwrap();
    git(&seed, &["add", "."]);
    git(&seed, &["commit", "--quiet", "-m", "Start"]);
    git(&seed, &["push", "--quiet", "origin", "main"]);

    // The cloud computer's account image cloned the repository before the
    // chat's base was pushed: the computer fetches it from the host.
    let checkout = root.join("cloud/checkout");
    std::fs::create_dir_all(checkout.parent().unwrap()).unwrap();
    git(
        checkout.parent().unwrap(),
        &["clone", "--quiet", host.to_str().unwrap(), "checkout"],
    );
    std::fs::write(seed.join("lib.rs"), "fn a() {}\nfn base() {}\n").unwrap();
    git(&seed, &["commit", "--quiet", "-am", "Base"]);
    git(&seed, &["push", "--quiet", "origin", "main"]);
    let base = git(&seed, &["rev-parse", "HEAD"]);

    let local = root.join("device/code/app");
    std::fs::create_dir_all(local.parent().unwrap()).unwrap();
    git(
        local.parent().unwrap(),
        &["clone", "--quiet", host.to_str().unwrap(), "app"],
    );
    git(&local, &["switch", "--quiet", "-c", "feature"]);
    std::fs::write(local.join("lib.rs"), "fn a() {}\nfn base() {}\nfn b() {}\n").unwrap();
    git(&local, &["commit", "--quiet", "-am", "Add b"]);
    std::fs::write(local.join("staged.rs"), "staged\n").unwrap();
    git(&local, &["add", "staged.rs"]);
    std::fs::write(local.join("README.md"), "hello\nunstaged\n").unwrap();
    std::fs::write(local.join("notes.txt"), "untracked\n").unwrap();
    std::fs::write(local.join(".env"), "SECRET=stays\n").unwrap();
    std::fs::write(local.join("big.bin"), vec![7u8; 3 * 1024 * 1024]).unwrap();

    let device = engine(&root.join("device/data"));
    device
        .workspace
        .create_chat(
            "local-chat",
            None,
            Some(&device.device_id),
            Some(config()),
            Some(local.to_string_lossy().into_owned()),
        )
        .unwrap();
    device.workspace.rename_chat("local-chat", "Add b").unwrap();
    let doc = device.doc_host.open("local-chat").unwrap();
    for (id, role, text) in [
        ("ask", zuse_doc::MessageRole::User, "Add a function b"),
        ("reply", zuse_doc::MessageRole::Assistant, "Added b."),
    ] {
        doc.doc()
            .push_message(&zuse_doc::SessionMessageEntry {
                id: id.into(),
                role,
                parts: vec![MessagePart::Text {
                    id: format!("{id}-t"),
                    text: text.into(),
                }],
                created_at: 1_700_000_000_000,
                device_id: device.device_id.clone(),
                status: Some(zuse_doc::MessageStatus::Complete),
                continuation_of: None,
                duration_ms: None,
            })
            .unwrap();
    }

    let computer = engine(&root.join("cloud/data"));
    computer
        .workspace
        .create_chat(
            SESSION,
            None,
            Some(&computer.device_id),
            Some(config()),
            Some(checkout.to_string_lossy().into_owned()),
        )
        .unwrap();
    let objects: Objects = Arc::default();
    let origin = storage(objects.clone()).await;
    let fake = Arc::new(Fake {
        computer: computer.rpc_service(),
        origin,
        objects,
        handoff: Mutex::new(None),
        created: Mutex::new(None),
        started: Mutex::new(None),
        failed: Mutex::new(None),
        commands: Mutex::new(Vec::new()),
        named: Mutex::new(Vec::new()),
        discarded: Mutex::new(Vec::new()),
    });
    World {
        _temporary: temporary,
        device,
        computer,
        fake,
        local,
        checkout,
        base,
    }
}

fn request() -> MoveChatToCloudRequest {
    MoveChatToCloudRequest {
        chat_id: "local-chat".into(),
        expected_account_id: "account".into(),
        expected_organization_id: None,
        request_id: REQUEST.into(),
        create: serde_json::json!({
            "projectId": "project-app", "providerId": "boxd", "baseRef": "main",
            "agent": "agent-a", "model": "model-a", "idempotencyKey": "ignored",
            "firstMessage": "never sent",
        }),
    }
}

#[test]
fn team_move_requests_an_empty_private_destination() {
    let mut request = request();
    assert!(computer_request(&request).unwrap().purpose.is_none());

    request.expected_organization_id = Some("team".into());
    let create = computer_request(&request).unwrap();
    assert_eq!(
        create.purpose.as_deref(),
        Some(zuse_protocol::handoff::WORKSPACE_MOVE_PURPOSE)
    );
    assert!(create.first_message.is_none());
    assert!(create.attachments.is_empty());
}

async fn run(world: &World) -> MoveProgress {
    let (sender, _receiver) = tokio::sync::watch::channel(MoveProgress::at(MoveStage::Preparing));
    world
        .device
        .rpc_service()
        .run_to_cloud(world.fake.as_ref(), &request(), &sender)
        .await
}

#[tokio::test]
async fn a_local_chat_moves_to_a_new_cloud_computer_with_its_history_and_changes() {
    let world = world().await;
    let done = run(&world).await;
    assert_eq!(done.stage, MoveStage::Done, "{:?}", done.error);
    assert_eq!(done.workspace_id.as_deref(), Some(WORKSPACE));
    assert_eq!(done.chat_id.as_deref(), Some(SESSION));

    // A new computer for the chat's project, keyed by the move, without a
    // first message of its own.
    let created = world.fake.created.lock().unwrap().clone().unwrap();
    assert_eq!(created["projectId"], "project-app");
    assert_eq!(created["idempotencyKey"], format!("handoff:{REQUEST}"));
    assert!(created.get("firstMessage").is_none());
    // The cloud chat carries the moved chat's name, never a generated one,
    // and the computer stays.
    assert_eq!(
        world.fake.named.lock().unwrap().as_slice(),
        [(WORKSPACE.to_owned(), "Add b".to_owned())]
    );
    assert!(world.fake.discarded.lock().unwrap().is_empty());

    // Only metadata went to the API; the parts went to storage, and left it
    // once the computer had them.
    let started = world.fake.started.lock().unwrap().clone().unwrap();
    assert!(started.to_string().len() < 2048, "{started}");
    assert_eq!(started["sourceChatId"], "local-chat");
    assert!(started["sizeBytes"].as_u64().unwrap() > 0);
    assert!(world.fake.objects.lock().unwrap().is_empty());

    // The code on the computer: the base from the host, the chat's branch,
    // each change as it was; ignored and large files stayed behind.
    let checkout = &world.checkout;
    assert_eq!(git(checkout, &["branch", "--show-current"]), "feature");
    assert_eq!(git(checkout, &["rev-parse", "HEAD~1"]), world.base);
    assert_eq!(
        lines(git(checkout, &["diff", "--cached", "--name-only"])),
        ["staged.rs"]
    );
    assert_eq!(
        lines(git(checkout, &["diff", "--name-only"])),
        ["README.md"]
    );
    assert_eq!(
        lines(git(
            checkout,
            &["ls-files", "--others", "--exclude-standard"]
        )),
        ["notes.txt"]
    );
    assert!(!checkout.join(".env").exists());
    assert!(!checkout.join("big.bin").exists());
    // Nothing changed on this computer's checkout, and nothing was pushed.
    assert_eq!(git(&world.local, &["branch", "--show-current"]), "feature");
    assert_eq!(
        lines(git(&world.local, &["diff", "--cached", "--name-only"])),
        ["staged.rs"]
    );
    assert!(
        git(&world.local, &["ls-remote", "origin", "feature"]).is_empty(),
        "nothing is pushed to the Git host"
    );

    // The chat on the computer: whole history, title, and what moved.
    let chat = world.computer.workspace.chat(SESSION).unwrap().unwrap();
    assert_eq!(chat.title.as_deref(), Some("Add b"));
    let entries = world
        .computer
        .doc_host
        .open(SESSION)
        .unwrap()
        .doc()
        .read_entries()
        .unwrap();
    // The two messages, then the seam the app draws as "Moved to Cloud".
    assert_eq!(entries.len(), 3);
    assert!(matches!(
        &entries[2].parts[..],
        [MessagePart::Moved { destination, back: false, .. }] if destination == "Cloud"
    ));
    let note = world.computer.sessions.take_handoff_note(SESSION).unwrap();
    assert!(
        note.contains("moved from the user's device to a cloud computer"),
        "{note}"
    );
    assert!(note.contains("Branch: feature."), "{note}");
    assert!(note.contains("Staged, still staged: staged.rs"), "{note}");
    assert!(note.contains(".env"), "{note}");
    assert!(note.contains("big.bin"), "{note}");

    // The chat here is inactive and says where it went.
    let moved = world.device.sessions.chat_move("local-chat").unwrap();
    assert!(!moved.moving);
    assert_eq!(moved.workspace_id, WORKSPACE);
    assert_eq!(moved.session_id, SESSION);
    assert_eq!(moved.destination_name, "Cloud");
    let refused = world
        .device
        .doc_host
        .queue_message("local-chat", "one more thing", Vec::new())
        .unwrap_err();
    assert!(refused.to_string().contains("moved to Cloud"), "{refused}");
    let status = world
        .device
        .rpc_service()
        .handle(
            zuse_protocol::handoff::LOCAL_CHAT_MOVE,
            serde_json::json!({"chatId":"local-chat"}),
        )
        .await
        .unwrap();
    let RpcReply::Value(status) = status else {
        panic!("a value");
    };
    assert_eq!(status["sessionId"], SESSION);
    // Listed with every other moved chat, so the app shows it once.
    let RpcReply::Value(all) = world
        .device
        .rpc_service()
        .handle(
            zuse_protocol::handoff::LOCAL_CHAT_MOVES,
            serde_json::json!({}),
        )
        .await
        .unwrap()
    else {
        panic!("a value");
    };
    assert_eq!(all["local-chat"]["workspaceId"], WORKSPACE);
    assert_eq!(all.as_object().unwrap().len(), 1);
    // The idle chat starts nothing on the computer on its own.
    assert!(world.fake.commands.lock().unwrap().is_empty());

    // A retry follows the finished move.
    let again = run(&world).await;
    assert_eq!(again.stage, MoveStage::Done);
    assert_eq!(again.handoff_id.as_deref(), Some(HANDOFF));

    // Moving back names the chat that continues it here.
    world
        .device
        .rpc_service()
        .note_moved_back(WORKSPACE, SESSION, "moved-back");
    assert_eq!(
        world
            .device
            .sessions
            .chat_move("local-chat")
            .unwrap()
            .returned_chat_id
            .as_deref(),
        Some("moved-back")
    );
}

#[tokio::test]
async fn a_failed_import_leaves_the_chat_here_and_active() {
    let world = world().await;
    // The computer's checkout has changes of its own: the restore refuses.
    std::fs::write(world.checkout.join("stray.txt"), "stray\n").unwrap();
    let failed = run(&world).await;
    assert_eq!(failed.stage, MoveStage::Failed);
    let reason = failed.error.unwrap();
    assert!(reason.contains("changes of its own"), "{reason}");
    assert_eq!(world.fake.state(), Some(State::Failed));
    assert!(world.device.sessions.chat_move("local-chat").is_none());
    world
        .device
        .doc_host
        .queue_message("local-chat", "still here", Vec::new())
        .unwrap();
    // No empty cloud chat stays behind: the computer the move started is
    // deleted, so it neither lists nor runs.
    assert_eq!(
        world.fake.discarded.lock().unwrap().as_slice(),
        [(WORKSPACE.to_owned(), format!("handoff-discard:{REQUEST}"))]
    );
}

#[test]
fn an_interrupted_turn_continues_first_then_the_carried_messages() {
    let conversation = serde_json::json!({
        "interrupted": true,
        "queuePaused": true,
        "queued": [{"id": "q1", "text": "then this", "issuedAt": 5}],
    });
    let requests: Vec<serde_json::Value> = continuation(&conversation, SESSION, HANDOFF)
        .into_iter()
        .map(|r| serde_json::to_value(r).unwrap())
        .collect();
    assert_eq!(requests.len(), 2, "{requests:?}");
    assert_eq!(requests[0]["action"]["type"], "queue");
    assert_eq!(
        requests[0]["action"]["input"]["text"],
        super::super::cloud_move::CONTINUE_PROMPT
    );
    assert_eq!(requests[1]["action"]["input"]["text"], "then this");
    assert!(requests.iter().all(|r| r["sessionId"] == SESSION));

    // Idle with a paused queue: the messages move, held as they were.
    let idle = serde_json::json!({
        "interrupted": false,
        "queuePaused": true,
        "queued": [{"id": "q1", "text": "later", "issuedAt": 5}],
    });
    let requests: Vec<serde_json::Value> = continuation(&idle, SESSION, HANDOFF)
        .into_iter()
        .map(|r| serde_json::to_value(r).unwrap())
        .collect();
    assert_eq!(requests[0]["action"]["type"], "pause-queue");
    assert_eq!(requests[1]["action"]["input"]["text"], "later");
    assert!(continuation(&serde_json::json!({}), SESSION, HANDOFF).is_empty());
}

/// A new computer adopts its conversation before the project is cloned:
/// the chat arrives while the conversation's folder is still empty, and
/// the checkout is swapped in a moment later.
#[tokio::test]
async fn a_chat_arriving_before_the_checkout_is_cloned_waits_for_it() {
    let world = world().await;
    let checkout = world.checkout.clone();
    let staged = checkout.with_file_name("staged-checkout");
    std::fs::rename(&checkout, &staged).unwrap();
    std::fs::create_dir(&checkout).unwrap();
    let swap = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(700)).await;
        std::fs::remove_dir(&checkout).unwrap();
        std::fs::rename(&staged, &checkout).unwrap();
    });
    let done = run(&world).await;
    swap.await.unwrap();
    assert_eq!(done.stage, MoveStage::Done, "{:?}", done.error);
    assert_eq!(
        git(&world.checkout, &["branch", "--show-current"]),
        "feature"
    );
    assert_eq!(
        lines(git(&world.checkout, &["diff", "--cached", "--name-only"])),
        ["staged.rs"]
    );
}

/// A folder that never becomes a checkout fails the move with where and
/// why, and the chat stays here.
#[tokio::test]
async fn a_folder_that_never_becomes_a_checkout_says_why() {
    let world = world().await;
    std::fs::remove_dir_all(&world.checkout).unwrap();
    std::fs::create_dir(&world.checkout).unwrap();
    let failed = run(&world).await;
    assert_eq!(failed.stage, MoveStage::Failed);
    let reason = failed.error.unwrap();
    assert!(reason.contains("the folder is empty"), "{reason}");
    assert!(
        reason.contains(&*world.checkout.to_string_lossy()),
        "{reason}"
    );
    assert!(world.device.sessions.chat_move("local-chat").is_none());
}

#[test]
fn a_folder_that_is_not_a_checkout_names_the_reason() {
    let temporary = tempfile::tempdir().unwrap();
    let missing = temporary.path().join("missing");
    assert_eq!(
        receive::not_a_checkout(&missing),
        "the folder doesn't exist"
    );
    let empty = temporary.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    assert_eq!(receive::not_a_checkout(&empty), "the folder is empty");
    let plain = temporary.path().join("plain");
    std::fs::create_dir(&plain).unwrap();
    std::fs::write(plain.join("file"), "x").unwrap();
    assert!(
        receive::not_a_checkout(&plain).contains("not a git repository"),
        "{}",
        receive::not_a_checkout(&plain)
    );
}
