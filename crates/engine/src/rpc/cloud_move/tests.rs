//! Two engines and a stand-in API: a cloud computer's engine captures the
//! chat, its sealed parts are served like object storage, and this
//! computer's engine restores and adopts it.
use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use zuse_protocol::cloud_handoff::cipher;

const KEY: [u8; 32] = [7; 32];
const HANDOFF: &str = "handoff_e2e";
const HOST_URL: &str = "git@git.example:acme/app.git";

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

struct Fake {
    source: Arc<EngineRpc>,
    source_chat: String,
    origin: String,
    objects: Arc<Mutex<BTreeMap<u64, Vec<u8>>>>,
    handoff: Mutex<api::Handoff>,
    upload: Mutex<Option<(u64, String)>>,
    repository: (String, Option<String>),
    interrupted: AtomicBool,
    export_error: Option<String>,
    failed: Mutex<Option<String>>,
    /// What the computer saw of the chat's turn when the export began.
    turn: super::super::handoff::HandoffTurn,
    /// The server-queued messages the handoff carries, and whether that
    /// queue was paused.
    carried: Mutex<(Vec<api::CarriedMessage>, bool)>,
    /// Files a carried message references, by path: name and bytes.
    files: Mutex<BTreeMap<String, (String, Vec<u8>)>>,
    /// What the destination said it can do.
    capabilities: Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl Server for Fake {
    async fn create(&self, request: &api::Create) -> anyhow::Result<api::Handoff> {
        *self.capabilities.lock().unwrap() = request.capabilities.clone();
        let mut handoff = self.handoff.lock().unwrap();
        if handoff.handoff_id.is_empty() {
            *handoff = api::Handoff {
                handoff_id: HANDOFF.into(),
                workspace_id: "workspace".into(),
                session_id: request.session_id.clone(),
                destination_device_id: request.destination_device_id.clone(),
                destination_name: request.destination_name.clone(),
                state: State::Preparing,
                size_bytes: None,
                sha256: None,
                source: None,
                local_chat_id: None,
                error: None,
                paused: false,
                created_at: 1,
                updated_at: 1,
                direction: Default::default(),
                source_device_id: None,
                source_chat_id: None,
            };
        }
        Ok(handoff.clone())
    }
    async fn interrupt(&self, session_id: &str) -> anyhow::Result<()> {
        assert_eq!(session_id, self.source_chat);
        self.interrupted.store(true, Ordering::SeqCst);
        Ok(())
    }
    async fn export(&self, handoff: &api::Handoff) -> anyhow::Result<()> {
        if let Some(error) = &self.export_error {
            let mut row = self.handoff.lock().unwrap();
            row.state = State::Failed;
            row.error = Some(error.clone());
            return Ok(());
        }
        let capture = self
            .source
            .capture_chat_handoff(&handoff.session_id, self.turn)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let bytes = std::fs::read(capture.checkpoint.file.path())?;
        let size = bytes.len() as u64;
        let mut objects = self.objects.lock().unwrap();
        for seq in 0..api::part_count(size) {
            let start = (seq * api::PART_BYTES) as usize;
            let end = start + api::part_len(size, seq) as usize;
            objects.insert(
                seq,
                cipher::seal(&KEY, HANDOFF, seq, size, &bytes[start..end]),
            );
        }
        *self.upload.lock().unwrap() = Some((size, capture.checkpoint.sha256.clone()));
        self.handoff.lock().unwrap().state = State::Uploading;
        Ok(())
    }
    async fn get(&self, _: &str) -> anyhow::Result<api::Handoff> {
        let mut handoff = self.handoff.lock().unwrap();
        // The computer commits once every part is up.
        if handoff.state == State::Uploading {
            handoff.state = State::Uploaded;
            return Ok(api::Handoff {
                state: State::Uploading,
                ..handoff.clone()
            });
        }
        Ok(handoff.clone())
    }
    async fn claim(&self, _: &str, device_id: &str) -> anyhow::Result<api::Claimed> {
        let mut handoff = self.handoff.lock().unwrap();
        assert_eq!(handoff.destination_device_id, device_id);
        assert!(matches!(handoff.state, State::Uploaded | State::Restoring));
        handoff.state = State::Restoring;
        let (size, sha256) = self.upload.lock().unwrap().clone().unwrap();
        let (carried, queue_paused) = self.carried.lock().unwrap().clone();
        Ok(api::Claimed {
            handoff: handoff.clone(),
            links: api::Links {
                handoff_id: HANDOFF.into(),
                key: zuse_protocol::cloud_assets::cipher::encode_key(&KEY),
                size_bytes: size,
                sha256,
                part_bytes: api::PART_BYTES,
                parts: (0..api::part_count(size))
                    .map(|seq| api::PartLink {
                        seq,
                        url: format!("{}/objects/{seq}", self.origin),
                    })
                    .collect(),
                expires_at: 0,
            },
            carried,
            queue_paused,
        })
    }
    async fn complete(
        &self,
        _: &str,
        device_id: &str,
        local_chat_id: &str,
    ) -> anyhow::Result<api::Handoff> {
        let mut handoff = self.handoff.lock().unwrap();
        assert_eq!(handoff.destination_device_id, device_id);
        assert_eq!(handoff.state, State::Restoring);
        handoff.state = State::Completed;
        handoff.local_chat_id = Some(local_chat_id.into());
        handoff.paused = true;
        Ok(handoff.clone())
    }
    async fn fail(&self, _: &str, reason: &str) -> anyhow::Result<()> {
        *self.failed.lock().unwrap() = Some(reason.into());
        let mut handoff = self.handoff.lock().unwrap();
        handoff.state = State::Failed;
        handoff.error = Some(reason.into());
        Ok(())
    }
    async fn repository(&self) -> anyhow::Result<(String, Option<String>)> {
        Ok(self.repository.clone())
    }
    async fn read_file(&self, path: &str) -> anyhow::Result<(String, Vec<u8>)> {
        self.files
            .lock()
            .unwrap()
            .get(path)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("The computer is unreachable."))
    }
}

/// Serves sealed parts like object storage does (GET, no credentials).
async fn storage(objects: Arc<Mutex<BTreeMap<u64, Vec<u8>>>>) -> String {
    use axum::{Router, extract::Path as AxumPath, http::StatusCode, routing::get};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().route(
        "/objects/{seq}",
        get(move |AxumPath(seq): AxumPath<u64>| {
            let objects = objects.clone();
            async move {
                match objects.lock().unwrap().get(&seq) {
                    Some(bytes) => Ok(bytes.clone()),
                    None => Err(StatusCode::NOT_FOUND),
                }
            }
        }),
    );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    origin
}

fn engine(root: &Path) -> crate::EngineCore {
    engine_with(root, Arc::new(HarnessRegistry::new()))
}

fn engine_with(root: &Path, registry: Arc<HarnessRegistry>) -> crate::EngineCore {
    crate::EngineCore::assemble_with_profile(
        crate::EngineProfile::local(root).unwrap(),
        registry,
        HarnessId::Mock,
        None,
    )
    .unwrap()
}

struct World {
    _temporary: tempfile::TempDir,
    root: PathBuf,
    source: crate::EngineCore,
    destination: crate::EngineCore,
    fake: Arc<Fake>,
    origin_repo: PathBuf,
    base: String,
}

fn entry(
    core: &crate::EngineCore,
    id: &str,
    role: zuse_doc::MessageRole,
    parts: Vec<MessagePart>,
) -> zuse_doc::SessionMessageEntry {
    zuse_doc::SessionMessageEntry {
        id: id.into(),
        role,
        parts,
        created_at: 1_700_000_000_000,
        device_id: core.device_id.clone(),
        status: Some(zuse_doc::MessageStatus::Complete),
        continuation_of: None,
        duration_ms: None,
    }
}

/// A repository on a stand-in Git host, the cloud computer's checkout of
/// it with every kind of change, and a chat whose transcript has a full
/// tool result saved.
async fn world(export_error: Option<&str>) -> World {
    world_with(
        export_error,
        Arc::new(HarnessRegistry::new()),
        Default::default(),
    )
    .await
}

async fn world_with(
    export_error: Option<&str>,
    registry: Arc<HarnessRegistry>,
    turn: super::super::handoff::HandoffTurn,
) -> World {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().to_path_buf();
    let origin_repo = root.join("host/acme/app.git");
    std::fs::create_dir_all(&origin_repo).unwrap();
    git(&origin_repo, &["init", "--bare", "--quiet", "-b", "main"]);
    let seed = root.join("seed");
    git(
        &root,
        &["clone", "--quiet", origin_repo.to_str().unwrap(), "seed"],
    );
    std::fs::write(seed.join("README.md"), "hello\n").unwrap();
    git(&seed, &["add", "."]);
    git(&seed, &["commit", "--quiet", "-m", "Init"]);
    std::fs::write(seed.join(".gitignore"), "target/\n").unwrap();
    std::fs::write(seed.join("lib.rs"), "fn a() {}\n").unwrap();
    git(&seed, &["add", "."]);
    git(&seed, &["commit", "--quiet", "-m", "Start"]);
    git(&seed, &["push", "--quiet", "origin", "main"]);
    let base = git(&seed, &["rev-parse", "HEAD"]);

    // The cloud computer's checkout: a local commit, staged, unstaged and
    // untracked work, and ignored build output that stays behind.
    let workspace = root.join("cloud/workspace");
    std::fs::create_dir_all(workspace.parent().unwrap()).unwrap();
    git(
        workspace.parent().unwrap(),
        &[
            "clone",
            "--quiet",
            origin_repo.to_str().unwrap(),
            "workspace",
        ],
    );
    git(&workspace, &["switch", "--quiet", "-c", "feature"]);
    std::fs::write(workspace.join("lib.rs"), "fn a() {}\nfn b() {}\n").unwrap();
    git(&workspace, &["commit", "--quiet", "-am", "Add b"]);
    std::fs::write(workspace.join("staged.rs"), "staged\n").unwrap();
    git(&workspace, &["add", "staged.rs"]);
    std::fs::write(workspace.join("README.md"), "hello\nunstaged\n").unwrap();
    std::fs::write(workspace.join("notes.txt"), "untracked\n").unwrap();
    std::fs::create_dir_all(workspace.join("target")).unwrap();
    std::fs::write(workspace.join("target/out.bin"), "build\n").unwrap();

    let source = engine(&root.join("cloud/data"));
    source
        .workspace
        .create_chat(
            "session-1",
            None,
            Some(&source.device_id),
            Some(ChatConfig {
                plan: false,
                harness: HarnessId::Mock,
                model: None,
                reasoning: None,
                model_options: Default::default(),
                sandbox: zuse_protocol::SandboxLevel::WorkspaceWrite,
            }),
            Some(workspace.to_string_lossy().into_owned()),
        )
        .unwrap();
    source.workspace.rename_chat("session-1", "Add b").unwrap();
    let payload = zuse_doc::SidecarPayload {
        part_id: "tool-1".into(),
        output: Some("test result: ok\n".repeat(500)),
        diff: None,
    };
    let (output_ref, diff_ref) = source
        .doc_host
        .persist_tool_sidecar("session-1", "reply", &payload)
        .unwrap();
    let doc = source.doc_host.open("session-1").unwrap();
    for message in [
        entry(
            &source,
            "ask",
            zuse_doc::MessageRole::User,
            vec![MessagePart::Text {
                id: "t0".into(),
                text: "Add a function b".into(),
            }],
        ),
        entry(
            &source,
            "reply",
            zuse_doc::MessageRole::Assistant,
            vec![
                MessagePart::Tool {
                    id: "tool-1".into(),
                    call: zuse_protocol::ToolCall::Exec {
                        command: "cargo test".into(),
                    },
                    is_error: false,
                    resolved: true,
                    output: Some("ok".into()),
                    diff: None,
                    output_ref,
                    output_bytes: None,
                    computer_label: None,
                    diff_ref,
                    diff_stats: None,
                    subagent_ref: None,
                    subagent_status: None,
                    subagent_tail: None,
                },
                MessagePart::Text {
                    id: "t1".into(),
                    text: "Added b and the tests pass.".into(),
                },
            ],
        ),
    ] {
        doc.doc().push_message(&message).unwrap();
    }

    let destination = engine_with(&root.join("device/data"), registry);
    let objects = Arc::new(Mutex::new(BTreeMap::new()));
    let origin = storage(objects.clone()).await;
    let url = origin_repo.to_string_lossy().into_owned();
    let fake = Arc::new(Fake {
        source: source.rpc_service(),
        source_chat: "session-1".into(),
        origin,
        objects,
        handoff: Mutex::new(api::Handoff {
            handoff_id: String::new(),
            workspace_id: String::new(),
            session_id: String::new(),
            destination_device_id: String::new(),
            destination_name: String::new(),
            state: State::Preparing,
            size_bytes: None,
            sha256: None,
            source: None,
            local_chat_id: None,
            error: None,
            paused: false,
            created_at: 0,
            updated_at: 0,
            direction: Default::default(),
            source_device_id: None,
            source_chat_id: None,
        }),
        upload: Mutex::new(None),
        repository: (crate::cloud::checkout_sync::normalize(HOST_URL), Some(url)),
        interrupted: AtomicBool::new(false),
        export_error: export_error.map(str::to_owned),
        failed: Mutex::new(None),
        turn,
        carried: Mutex::new((Vec::new(), false)),
        files: Mutex::new(BTreeMap::new()),
        capabilities: Mutex::new(Vec::new()),
    });
    World {
        _temporary: temporary,
        root,
        source,
        destination,
        fake,
        origin_repo,
        base,
    }
}

fn request() -> MoveCloudChatRequest {
    MoveCloudChatRequest {
        workspace_id: "workspace".into(),
        session_id: "session-1".into(),
        expected_account_id: "account".into(),
        expected_organization_id: None,
        destination_name: "Studio Linux".into(),
        request_id: "8a4f3c1e-2b7d-4e8f-9a0b-1c2d3e4f5a6b".into(),
    }
}

async fn run(world: &World, home: &Path) -> MoveProgress {
    let destination = Destination {
        root: home.join("zuse/cloud/handoff"),
        stores: crate::handoff_sessions::Stores {
            claude_projects: home.join(".claude/projects"),
            codex_sessions: home.join(".codex/sessions"),
        },
    };
    let (sender, _receiver) = tokio::sync::watch::channel(MoveProgress::at(MoveStage::Preparing));
    world
        .destination
        .rpc_service()
        .run_cloud_move(world.fake.as_ref(), &destination, &request(), &sender)
        .await
}

fn lines(text: String) -> Vec<String> {
    text.lines().map(str::to_owned).collect()
}

#[tokio::test]
async fn a_cloud_chat_moves_into_a_worktree_of_the_users_clone_with_its_history_and_changes() {
    let world = world(None).await;
    // The user already has a clone of the repository open as a project.
    let clone = world.root.join("device/code/app");
    std::fs::create_dir_all(clone.parent().unwrap()).unwrap();
    git(
        clone.parent().unwrap(),
        &[
            "clone",
            "--quiet",
            world.origin_repo.to_str().unwrap(),
            "app",
        ],
    );
    // Its origin names the Git host over SSH; this test's "SSH" serves the
    // local stand-in repository, with this clone's own settings.
    let ssh = world.root.join("fake-ssh.sh");
    std::fs::write(
        &ssh,
        format!(
            "#!/bin/sh\nexec git-upload-pack '{}'\n",
            world.origin_repo.display()
        ),
    )
    .unwrap();
    git(&clone, &["remote", "set-url", "origin", HOST_URL]);
    git(
        &clone,
        &[
            "config",
            "core.sshCommand",
            &format!("sh {}", ssh.display()),
        ],
    );
    // The clone is behind: the chat's base comes from the Git host.
    for args in [
        vec!["reset", "--quiet", "--hard", "HEAD~1"],
        vec!["remote", "set-head", "origin", "-d"],
        vec!["update-ref", "-d", "refs/remotes/origin/main"],
        vec!["reflog", "expire", "--expire=now", "--all"],
        vec!["gc", "--quiet", "--prune=now"],
    ] {
        git(&clone, &args);
    }
    assert!(
        std::process::Command::new("git")
            .current_dir(&clone)
            .args(["cat-file", "-e", &format!("{}^{{commit}}", world.base)])
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .code()
            != Some(0)
    );
    let device = world.destination.device_id.clone();
    world
        .destination
        .workspace
        .create_space(
            "project-app",
            &device,
            &clone.to_string_lossy(),
            Some("app".into()),
            true,
        )
        .unwrap();
    let home = world.root.join("device/home");
    let done = run(&world, &home).await;
    assert_eq!(done.stage, MoveStage::Done, "{:?}", done.error);
    assert!(world.fake.interrupted.load(Ordering::SeqCst));
    let chat_id = moved_chat_id(HANDOFF);
    assert_eq!(done.chat_id.as_deref(), Some(chat_id.as_str()));
    assert_eq!(done.space_id.as_deref(), Some("project-app"));
    let timings = done.timings.clone().unwrap();
    assert!(timings.size_bytes > 0);

    // The code: `~/zuse/cloud/handoff/<owner>-<repo>/<chat>`, a worktree of
    // the user's clone, on the chat's branch with each change as it was.
    let folder = PathBuf::from(done.path.clone().unwrap());
    assert!(folder.starts_with(home.join("zuse/cloud/handoff")));
    assert!(
        folder
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .ends_with("acme-app")
    );
    assert_eq!(
        git(&folder, &["rev-parse", "--git-common-dir"]),
        clone.join(".git").canonicalize().unwrap().to_string_lossy()
    );
    assert_eq!(git(&folder, &["branch", "--show-current"]), "feature");
    assert_eq!(git(&folder, &["rev-parse", "HEAD~1"]), world.base);
    assert_eq!(
        lines(git(&folder, &["diff", "--cached", "--name-only"])),
        ["staged.rs"]
    );
    assert_eq!(lines(git(&folder, &["diff", "--name-only"])), ["README.md"]);
    assert_eq!(
        lines(git(
            &folder,
            &["ls-files", "--others", "--exclude-standard"]
        )),
        ["notes.txt"]
    );
    assert!(!folder.join("target").exists());
    assert_eq!(
        std::fs::read_to_string(folder.join("README.md")).unwrap(),
        "hello\nunstaged\n"
    );

    // The chat: whole history, full tool results, title, folder.
    let chat = world.destination.workspace.chat(&chat_id).unwrap().unwrap();
    assert_eq!(chat.title.as_deref(), Some("Add b"));
    assert_eq!(chat.cwd.as_deref(), Some(folder.to_string_lossy().as_ref()));
    assert_eq!(chat.device_id, device);
    let entries = world
        .destination
        .doc_host
        .open(&chat_id)
        .unwrap()
        .doc()
        .read_entries()
        .unwrap();
    // The two messages, then the seam the app draws as "Moved back to …".
    assert_eq!(entries.len(), 3);
    assert!(entries.iter().all(|e| e.device_id == device));
    assert!(matches!(
        &entries[2].parts[..],
        [MessagePart::Moved { destination, back: true, .. }] if destination == "Studio Linux"
    ));
    let MessagePart::Tool {
        output_ref: Some(reference),
        ..
    } = &entries[1].parts[0]
    else {
        panic!("tool result kept its full output");
    };
    assert!(reference.starts_with(&format!("{chat_id}/")));
    let page = world
        .destination
        .doc_host
        .fetch_tool_blob_page(reference, 0, 64 * 1024)
        .await
        .unwrap();
    assert!(page.text.starts_with("test result: ok\n"));

    // The agent's next prompt starts with what moved.
    let note = world
        .destination
        .sessions
        .take_handoff_note(&chat_id)
        .unwrap();
    assert!(note.contains("Studio Linux"), "{note}");
    assert!(note.contains(&folder.to_string_lossy().into_owned()));
    assert!(note.contains("Branch: feature."));
    assert!(note.contains("Staged, still staged: staged.rs"));
    assert!(note.contains("Untracked, still untracked: notes.txt"));
    assert!(note.contains("ignored by .gitignore"), "{note}");

    // The turn was idle on the computer: nothing starts here on its own.
    let queue = world
        .destination
        .doc_host
        .open(&chat_id)
        .unwrap()
        .doc()
        .read_queue()
        .unwrap();
    assert!(queue.is_empty());

    // The computer was told; the same request returns the same chat.
    assert_eq!(world.fake.handoff.lock().unwrap().state, State::Completed);
    let again = run(&world, &home).await;
    assert_eq!(again.stage, MoveStage::Done);
    assert_eq!(again.chat_id.as_deref(), Some(chat_id.as_str()));
    world.source.sessions.shutdown().await;
    world.destination.sessions.shutdown().await;
}

#[tokio::test]
async fn a_refused_export_leaves_the_chat_on_its_computer() {
    let world = world(Some(
        "Finish or abort the rebase in progress before handing off",
    ))
    .await;
    let home = world.root.join("device/home");
    let done = run(&world, &home).await;
    assert_eq!(done.stage, MoveStage::Failed);
    assert_eq!(
        done.error.as_deref(),
        Some("Finish or abort the rebase in progress before handing off")
    );
    // The computer's own failure is not reported over again.
    assert!(world.fake.failed.lock().unwrap().is_none());
    assert!(
        world
            .destination
            .workspace
            .chat(&moved_chat_id(HANDOFF))
            .unwrap()
            .is_none()
    );
    assert!(!home.join("zuse").exists());
    world.source.sessions.shutdown().await;
    world.destination.sessions.shutdown().await;
}

/// Records each prompt the agent is given.
struct Prompts(Arc<Mutex<Vec<String>>>);

#[async_trait::async_trait]
impl zuse_providers::Harness for Prompts {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Prompt fixture"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> zuse_protocol::SteeringMode {
        zuse_protocol::SteeringMode::TurnBoundary
    }
    fn reasoning_levels(&self) -> &[zuse_protocol::ReasoningLevel] {
        &[]
    }
    async fn models(&self) -> Result<Vec<zuse_protocol::Model>, zuse_providers::HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: zuse_protocol::RunRequest,
        mut controls: zuse_providers::RunControls,
    ) -> Result<
        futures::stream::BoxStream<'static, Result<AgentEvent, zuse_providers::HarnessError>>,
        zuse_providers::HarnessError,
    > {
        self.0.lock().unwrap().push(request.prompt);
        // A message sent while the runtime is still warm arrives here.
        let prompts = self.0.clone();
        tokio::spawn(async move {
            while let Some(message) = controls.steering.recv().await {
                prompts.lock().unwrap().push(message.prompt);
            }
        });
        Ok(futures::stream::iter(vec![Ok(AgentEvent::Done {
            status: zuse_protocol::DoneStatus::Completed,
            result: None,
            error: None,
            session_id: None,
        })])
        .boxed())
    }
}

#[tokio::test]
async fn a_turn_the_move_stopped_continues_on_the_device_then_its_queue_runs() {
    let prompts = Arc::new(Mutex::new(Vec::new()));
    let registry = Arc::new(HarnessRegistry::new());
    registry.register(Arc::new(Prompts(prompts.clone())));
    let turn = super::super::handoff::HandoffTurn {
        interrupted: true,
        approval_cancelled: true,
    };
    let world = world_with(None, registry, turn).await;
    let mut queued = zuse_doc::QueuedMessage::new("q-docs", "Then update the docs", "cloud");
    queued.issued_at = 5;
    // Queued behind the turn on the computer (paused there, as the
    // handoff's stop leaves it).
    world
        .source
        .doc_host
        .queue_moved_rows("session-1", &[queued])
        .unwrap();
    let home = world.root.join("device/home");
    let done = run(&world, &home).await;
    assert_eq!(done.stage, MoveStage::Done, "{:?}", done.error);
    let deadline = Instant::now() + Duration::from_secs(10);
    while prompts.lock().unwrap().len() < 2 {
        if Instant::now() >= deadline {
            let doc = world
                .destination
                .doc_host
                .open(&moved_chat_id(HANDOFF))
                .unwrap();
            panic!(
                "{:?} queue={:?} paused={} status={:?}",
                prompts.lock().unwrap(),
                doc.doc().read_queue().unwrap(),
                doc.queue_paused(),
                world
                    .destination
                    .sessions
                    .session_status(&moved_chat_id(HANDOFF))
            );
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let prompts = prompts.lock().unwrap().clone();
    // First the stopped turn continues, led by what moved and what the
    // move did to the turn; then the message queued on the computer.
    assert!(prompts[0].contains("<handoff>"), "{}", prompts[0]);
    assert!(
        prompts[0].contains("stopped your last turn"),
        "{}",
        prompts[0]
    );
    assert!(prompts[0].contains("approval or question was cancelled"));
    assert!(prompts[0].ends_with(CONTINUE_PROMPT), "{}", prompts[0]);
    assert!(
        prompts[1].contains("Then update the docs"),
        "{}",
        prompts[1]
    );
    assert!(!prompts[1].contains("<handoff>"));
    world.source.sessions.shutdown().await;
    world.destination.sessions.shutdown().await;
}

fn carried(
    queue: &str,
    text: &str,
    attachments: Vec<zuse_protocol::cloud_assets::Asset>,
    computer_files: Vec<String>,
) -> api::CarriedMessage {
    api::CarriedMessage {
        queue_id: queue.into(),
        message_id: format!("m-{queue}"),
        text: text.into(),
        attachments,
        computer_files,
        hold_for_turn_end: false,
        queued_at: 7,
    }
}

/// Every file under `dir` named `name`, with its bytes.
fn found(dir: &Path, name: &str) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(found(&path, name));
        } else if path.file_name().is_some_and(|n| n == name) {
            out.push(std::fs::read(&path).unwrap());
        }
    }
    out
}

#[tokio::test]
async fn messages_queued_on_the_server_move_too_and_run_after_the_computers_own() {
    use base64::Engine as _;
    let prompts = Arc::new(Mutex::new(Vec::new()));
    let registry = Arc::new(HarnessRegistry::new());
    registry.register(Arc::new(Prompts(prompts.clone())));
    let turn = super::super::handoff::HandoffTurn {
        interrupted: true,
        approval_cancelled: false,
    };
    let world = world_with(None, registry, turn).await;
    let mut queued = zuse_doc::QueuedMessage::new("q-docs", "Then update the docs", "cloud");
    queued.issued_at = 5;
    world
        .source
        .doc_host
        .queue_moved_rows("session-1", &[queued])
        .unwrap();
    // Still on the server: one with a server-held file, one with only a
    // file on the computer.
    let shot = b"server-held screenshot".to_vec();
    let asset = zuse_protocol::cloud_assets::Asset {
        asset_id: "asset-shot".into(),
        mime_type: "image/png".into(),
        original_name: "shot.png".into(),
        size_bytes: shot.len(),
        sha256: base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(sha2::Sha256::digest(&shot)),
    };
    let reference = crate::cloud::task_commands::asset_ref(&asset).unwrap();
    let notes = "/home/zuse/.zuse/uploads/up-1/notes.txt".to_owned();
    *world.fake.carried.lock().unwrap() = (
        vec![
            carried("s1", "Then ship it", vec![asset], Vec::new()),
            carried("s2", "", Vec::new(), vec![notes.clone()]),
        ],
        false,
    );
    {
        let mut files = world.fake.files.lock().unwrap();
        files.insert(reference, ("shot.png".into(), shot.clone()));
        files.insert(notes, ("notes.txt".into(), b"computer notes".to_vec()));
    }
    let home = world.root.join("device/home");
    let done = run(&world, &home).await;
    assert_eq!(done.stage, MoveStage::Done, "{:?}", done.error);
    assert_eq!(
        *world.fake.capabilities.lock().unwrap(),
        vec![api::CARRY_QUEUE_CAPABILITY.to_owned()]
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while prompts.lock().unwrap().len() < 4 {
        if Instant::now() >= deadline {
            let doc = world
                .destination
                .doc_host
                .open(&moved_chat_id(HANDOFF))
                .unwrap();
            panic!(
                "{:?} queue={:?}",
                prompts.lock().unwrap(),
                doc.doc().read_queue().unwrap(),
            );
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let prompts = prompts.lock().unwrap().clone();
    // The stopped turn, then the computer's queue, then the server's.
    assert!(prompts[0].ends_with(CONTINUE_PROMPT), "{}", prompts[0]);
    assert!(
        prompts[1].contains("Then update the docs"),
        "{}",
        prompts[1]
    );
    assert!(prompts[2].contains("Then ship it"), "{}", prompts[2]);
    assert!(
        prompts[3].contains("[Attachment: notes.txt]"),
        "{}",
        prompts[3]
    );
    // Both files were read and kept with this computer's uploads.
    let data = world.root.join("device/data");
    assert_eq!(found(&data, "shot.png"), vec![shot]);
    assert_eq!(found(&data, "notes.txt"), vec![b"computer notes".to_vec()]);
    world.source.sessions.shutdown().await;
    world.destination.sessions.shutdown().await;
}

#[tokio::test]
async fn a_carried_file_that_cannot_be_read_fails_the_handoff() {
    let world = world(None).await;
    *world.fake.carried.lock().unwrap() = (
        vec![carried(
            "s1",
            "Then ship it",
            Vec::new(),
            vec!["/home/zuse/.zuse/uploads/up-1/gone.txt".into()],
        )],
        false,
    );
    let home = world.root.join("device/home");
    let done = run(&world, &home).await;
    assert_eq!(done.stage, MoveStage::Failed);
    // Failing the handoff puts the messages back in the server's queue.
    assert!(world.fake.failed.lock().unwrap().is_some());
    assert!(!home.join("zuse").exists(), "nothing landed here");
    world.source.sessions.shutdown().await;
    world.destination.sessions.shutdown().await;
}

#[test]
fn only_an_interrupted_turn_continues_on_its_own() {
    let queued = serde_json::json!([{"id": "q1", "text": "Next", "issuedAt": 3}]);
    let (rows, paused) = moved_queue(
        &serde_json::json!({"interrupted": true, "queued": queued, "queuePaused": true}),
        Vec::new(),
        false,
        "chat",
        "device",
    );
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].text, CONTINUE_PROMPT);
    assert_eq!((rows[1].id.as_str(), rows[1].issued_at), ("q1", 3));
    assert!(!paused);
    let (rows, paused) = moved_queue(
        &serde_json::json!({"interrupted": false, "queued": queued, "queuePaused": true}),
        Vec::new(),
        false,
        "chat",
        "device",
    );
    assert_eq!(rows.len(), 1);
    assert!(paused, "the source's pause moves with its messages");
    let (rows, _) = moved_queue(
        &serde_json::json!({"version": 2}),
        Vec::new(),
        false,
        "chat",
        "device",
    );
    assert!(rows.is_empty(), "older checkpoints start nothing");
    // The server's queue follows the computer's, and its pause holds too.
    let server = vec![zuse_doc::QueuedMessage::new(
        "m-server",
        "Then ship",
        "device",
    )];
    let (rows, paused) = moved_queue(
        &serde_json::json!({"interrupted": true, "queued": queued}),
        server.clone(),
        true,
        "chat",
        "device",
    );
    let ids: Vec<_> = rows.iter().map(|row| row.id.as_str()).collect();
    assert_eq!(ids, ["chat-continue", "q1", "m-server"]);
    assert!(!paused, "a stopped turn continues");
    let (_, paused) = moved_queue(
        &serde_json::json!({"interrupted": false}),
        server,
        true,
        "chat",
        "device",
    );
    assert!(paused, "the server queue's pause moves with its messages");
}
