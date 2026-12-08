#![cfg(unix)]
use async_trait::async_trait;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    os::unix::fs::{PermissionsExt, symlink},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
    },
};
use tokio_util::sync::CancellationToken;
use zuse_harness::{
    native::RootStore,
    native_tools::{permission::RuntimeMode, *},
    processes::*,
    *,
};
struct Notices;
#[async_trait]
impl ProcessNotifier for Notices {
    async fn notify(&self, _: ProcessNotice) -> Result<(), Error> {
        Ok(())
    }
}
#[derive(Default)]
struct Callbacks {
    allow: AtomicBool,
    approvals: AtomicUsize,
    plans: Mutex<Vec<Vec<PlanStep>>>,
}
#[async_trait]
impl NativeCallbacks for Callbacks {
    fn approvals(&self) -> bool {
        true
    }
    fn questions(&self) -> bool {
        true
    }
    fn plans(&self) -> bool {
        true
    }
    async fn approve(&self, _: ApprovalRequest, _: ToolContext) -> Result<bool, Error> {
        self.approvals.fetch_add(1, Ordering::SeqCst);
        Ok(self.allow.load(Ordering::Acquire))
    }
    async fn question(
        &self,
        question: String,
        options: Option<Vec<String>>,
        _: ToolContext,
    ) -> Result<String, Error> {
        assert_eq!(question, "Which approach?");
        assert_eq!(options.unwrap(), ["A", "B"]);
        Ok("B".into())
    }
    async fn plan(&self, steps: Vec<PlanStep>, _: ToolContext) -> Result<(), Error> {
        self.plans.lock().unwrap().push(steps);
        Ok(())
    }
}
fn context(agent: &str) -> ToolContext {
    ToolContext {
        agent_id: agent.into(),
        call_id: uuid::Uuid::new_v4().to_string(),
        cancel: CancellationToken::new(),
        permission_mode: PermissionMode::Default,
        read_only: false,
    }
}
fn value(output: ToolOutput) -> Value {
    let ToolOutput::Text(text) = output else {
        panic!("Expected text")
    };
    serde_json::from_str(&text).unwrap()
}
struct Fixture {
    tools: Arc<NativeTools>,
    _owner: RootStore,
    root: tempfile::TempDir,
    checkout: PathBuf,
    mode: Arc<AtomicU8>,
}
impl Fixture {
    async fn new(callbacks: Option<Arc<dyn NativeCallbacks>>) -> Self {
        Self::with_extensions(callbacks, None).await
    }
    async fn with_extensions(
        callbacks: Option<Arc<dyn NativeCallbacks>>,
        extensions: Option<Arc<dyn Extensions>>,
    ) -> Self {
        let root = tempfile::tempdir().unwrap();
        let checkout = root.path().join("checkout");
        std::fs::create_dir(&checkout).unwrap();
        let checkout = std::fs::canonicalize(checkout).unwrap();
        let owner = RootStore::acquire(root.path(), "root").unwrap();
        let mode = Arc::new(AtomicU8::new(0));
        let mut processes = ProcessOptions::new(
            "root".into(),
            owner.directory().join("artifacts"),
            Arc::new(Notices),
        )
        .unwrap();
        processes.command_host = env!("CARGO_BIN_EXE_zuse-command-host").into();
        let current = mode.clone();
        let tools = Arc::new(
            NativeTools::open(NativeOptions {
                extensions,
                cwd: checkout.clone(),
                lock_directory: root.path().join("harness/file-locks"),
                processes,
                runtime_mode: Arc::new(move || match current.load(Ordering::Acquire) {
                    1 => RuntimeMode::Auto,
                    2 => RuntimeMode::ApprovalRequired,
                    _ => RuntimeMode::FullAccess,
                }),
                callbacks,
                ripgrep: "rg".into(),
            })
            .await
            .unwrap(),
        );
        Self {
            tools,
            _owner: owner,
            root,
            checkout,
            mode,
        }
    }
    async fn call(&self, name: &str, input: Value) -> Result<ToolOutput, Error> {
        self.tools.execute(name, input, context("root")).await
    }
    async fn read(&self, path: &str) -> Value {
        value(self.call("read_file", json!({"path":path})).await.unwrap())
    }
}
#[tokio::test]
async fn file_edits_require_fresh_hashes_and_commit_all_replacements_together() {
    let fixture = Fixture::new(None).await;
    assert!(
        fixture
            .call("write_file", json!({"path":"missing.txt","content":"x"}))
            .await
            .is_err()
    );
    assert!(!fixture.checkout.join("missing.txt").exists());
    fixture
        .call(
            "write_file",
            json!({"path":"src/script","content":"alpha beta\n","expected_hash":null}),
        )
        .await
        .unwrap();
    std::fs::set_permissions(
        fixture.checkout.join("src/script"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let initial = fixture.read("src/script").await;
    assert!(fixture.call("multi_edit",json!({"path":"src/script","expected_hash":initial["hash"],"edits":[{"old_string":"alpha","new_string":"first"},{"old_string":"missing","new_string":"second"}]})).await.is_err());
    assert_eq!(
        std::fs::read_to_string(fixture.checkout.join("src/script")).unwrap(),
        "alpha beta\n"
    );
    fixture.call("multi_edit",json!({"path":"src/script","expected_hash":initial["hash"],"edits":[{"old_string":"alpha","new_string":"first"},{"old_string":"beta","new_string":"second"}]})).await.unwrap();
    assert_eq!(
        fixture.read("src/script").await["content"],
        "first second\n"
    );
    assert_eq!(
        std::fs::metadata(fixture.checkout.join("src/script"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o755
    );
    assert!(
        fixture
            .call(
                "write_file",
                json!({"path":"src/script","content":"overwrite","expected_hash":null})
            )
            .await
            .is_err()
    );
    assert!(fixture.call("edit_file",json!({"path":"src/script","expected_hash":initial["hash"],"old_string":"first","new_string":"stale"})).await.is_err());
    std::fs::write(fixture.checkout.join("overlap"), "aaa").unwrap();
    let overlap = fixture.read("overlap").await;
    assert!(fixture.call("edit_file",json!({"path":"overlap","expected_hash":overlap["hash"],"old_string":"aa","new_string":"b"})).await.is_err());
    fixture.tools.close().await;
}
#[tokio::test]
async fn checkout_paths_cannot_escape_through_traversal_or_symlinks() {
    let fixture = Fixture::new(None).await;
    let outside = fixture.root.path().join("outside.txt");
    std::fs::write(&outside, "private outside").unwrap();
    symlink(&outside, fixture.checkout.join("escape")).unwrap();
    for path in ["../outside.txt", "escape"] {
        assert!(
            fixture
                .call("read_file", json!({"path":path}))
                .await
                .is_err()
        );
        assert!(
            fixture
                .call(
                    "write_file",
                    json!({"path":path,"content":"bad","expected_hash":null})
                )
                .await
                .is_err()
        );
    }
    assert_eq!(std::fs::read_to_string(outside).unwrap(), "private outside");
    std::fs::write(fixture.checkout.join("ordinary"), "inside").unwrap();
    symlink("ordinary", fixture.checkout.join("alias")).unwrap();
    assert_eq!(fixture.read("alias").await["content"], "inside");
    std::fs::write(fixture.checkout.join(".env"), "sensitive").unwrap();
    symlink(".env", fixture.checkout.join("innocent-name")).unwrap();
    assert!(
        fixture
            .call("read_file", json!({"path":"innocent-name"}))
            .await
            .is_err()
    );
    let entries = value(fixture.call("list_directory", json!({})).await.unwrap());
    assert!(
        entries
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["name"] == "escape" && e["type"] == "symlink")
    );
    fixture.tools.close().await;
}
#[tokio::test]
async fn read_only_context_and_runtime_policy_cannot_be_overridden_by_tool_arguments() {
    let callback = Arc::new(Callbacks::default());
    let fixture = Fixture::new(Some(callback.clone())).await;
    let mut readonly = context("child");
    readonly.read_only = true;
    assert!(
        fixture
            .tools
            .execute(
                "write_file",
                json!({"path":"denied","content":"x","expected_hash":null}),
                readonly
            )
            .await
            .is_err()
    );
    assert!(!fixture.checkout.join("denied").exists());
    assert_eq!(callback.approvals.load(Ordering::SeqCst), 0);
    fixture.mode.store(1, Ordering::Release);
    let mut accepts = context("root");
    accepts.permission_mode = PermissionMode::AcceptEdits;
    assert!(
        fixture
            .tools
            .execute(
                "write_file",
                json!({"path":"denied","content":"x","expected_hash":null}),
                accepts.clone()
            )
            .await
            .is_err()
    );
    fixture.mode.store(2, Ordering::Release);
    fixture
        .tools
        .execute(
            "write_file",
            json!({"path":"allowed","content":"x","expected_hash":null}),
            accepts,
        )
        .await
        .unwrap();
    assert!(fixture.call("write_file",json!({"path":"denied","content":"x","expected_hash":null,"permissionMode":"full-access"})).await.is_err());
    fixture.mode.store(0, Ordering::Release);
    std::fs::write(fixture.checkout.join(".env"), "secret").unwrap();
    assert!(
        fixture
            .call("read_file", json!({"path":".env"}))
            .await
            .is_err()
    );
    callback.allow.store(true, Ordering::Release);
    assert_eq!(fixture.read(".env").await["content"], "secret");
    fixture.tools.close().await;
}
#[tokio::test]
async fn concurrent_roots_share_file_locks_and_only_one_stale_hash_writer_commits() {
    let fixture = Fixture::new(None).await;
    std::fs::write(fixture.checkout.join("shared"), "initial").unwrap();
    let initial = fixture.read("shared").await;
    let owner = RootStore::acquire(fixture.root.path(), "root-two").unwrap();
    let processes = ProcessOptions::new(
        "root-two".into(),
        owner.directory().join("artifacts"),
        Arc::new(Notices),
    )
    .unwrap();
    let second = NativeTools::open(NativeOptions {
        extensions: None,
        cwd: fixture.checkout.clone(),
        lock_directory: fixture.root.path().join("harness/file-locks"),
        processes,
        runtime_mode: Arc::new(|| RuntimeMode::FullAccess),
        callbacks: None,
        ripgrep: "rg".into(),
    })
    .await
    .unwrap();
    let left = fixture.tools.execute(
        "write_file",
        json!({"path":"shared","content":"left","expected_hash":initial["hash"]}),
        context("root"),
    );
    let right = second.execute(
        "write_file",
        json!({"path":"shared","content":"right","expected_hash":initial["hash"]}),
        context("root-two"),
    );
    let (left, right) = tokio::join!(left, right);
    assert_ne!(left.is_ok(), right.is_ok());
    let content = std::fs::read_to_string(fixture.checkout.join("shared")).unwrap();
    assert!(content == "left" || content == "right");
    second.close().await;
    fixture.tools.close().await;
}
#[tokio::test]
async fn large_reads_preserve_edit_metadata_and_binary_and_image_reads_stay_bounded() {
    let fixture = Fixture::new(None).await;
    let large = "界".repeat(20000);
    std::fs::write(fixture.checkout.join("large"), &large).unwrap();
    let result = fixture.read("large").await;
    assert_eq!(result["truncated"], true);
    assert!(result["hash"].as_str().unwrap().len() == 64);
    let artifact = PathBuf::from(result["artifact"].as_str().unwrap());
    let full: Value = serde_json::from_slice(&std::fs::read(&artifact).unwrap()).unwrap();
    assert_eq!(full["content"], large);
    assert_eq!(full["hash"], result["hash"]);
    let mut cursor = 0u64;
    let mut retained = String::new();
    loop {
        let page = value(
            fixture
                .call(
                    "read_artifact",
                    json!({"artifact":artifact,"offset":cursor,"max_bytes":16000}),
                )
                .await
                .unwrap(),
        );
        retained.push_str(page["text"].as_str().unwrap());
        cursor = page["next_cursor"].as_u64().unwrap();
        if page["has_more"] == false {
            break;
        }
    }
    assert_eq!(serde_json::from_str::<Value>(&retained).unwrap(), full);
    assert!(
        fixture
            .call("read_artifact", json!({"artifact":"../../checkpoint.json"}))
            .await
            .is_err()
    );
    let linked = artifact
        .parent()
        .unwrap()
        .join(format!("{}.result.json", uuid::Uuid::new_v4()));
    std::os::unix::fs::symlink(fixture.checkout.join("large"), &linked).unwrap();
    assert!(
        fixture
            .call("read_artifact", json!({"artifact":linked}))
            .await
            .is_err()
    );

    assert_eq!(
        std::fs::metadata(artifact).unwrap().permissions().mode() & 0o777,
        0o600
    );
    std::fs::write(fixture.checkout.join("binary"), b"a\0b").unwrap();
    assert!(
        fixture
            .call("read_file", json!({"path":"binary"}))
            .await
            .is_err()
    );
    std::fs::write(
        fixture.checkout.join("oversized"),
        vec![b'x'; 2 * 1024 * 1024 + 1],
    )
    .unwrap();
    assert!(
        fixture
            .call("read_file", json!({"path":"oversized"}))
            .await
            .is_err()
    );
    std::fs::write(fixture.checkout.join("image.png"), b"\x89PNG\r\n\x1a\n").unwrap();
    let output = fixture
        .call("read_image", json!({"path":"image.png"}))
        .await
        .unwrap();
    assert!(output.validate());
    assert!(matches!(output, ToolOutput::Content { .. }));
    fixture.tools.close().await;
}
#[tokio::test]
async fn tool_dispatch_keeps_background_commands_alive_and_routes_search_and_questions() {
    let callback = Arc::new(Callbacks::default());
    let fixture = Fixture::new(Some(callback.clone())).await;
    let turn = context("root");
    let execution = value(
        fixture
            .tools
            .execute(
                "exec_command",
                json!({"command":"read line; printf '%s' \"$line\"","yield_time_ms":0}),
                turn.clone(),
            )
            .await
            .unwrap(),
    );
    let id = execution["process"]["id"].as_str().unwrap();
    turn.cancel.cancel();
    let running = value(
        fixture
            .call("wait_process", json!({"process_id":id,"timeout_ms":0}))
            .await
            .unwrap(),
    );
    assert_eq!(running["process"]["status"], "running", "{running}");
    fixture
        .call(
            "write_stdin",
            json!({"process_id":id,"data":"hello\n","eof":true}),
        )
        .await
        .unwrap();
    let completed = value(
        fixture
            .call("wait_process", json!({"process_id":id,"timeout_ms":30000}))
            .await
            .unwrap(),
    );
    assert_eq!(completed["process"]["status"], "exited", "{completed}");
    assert_eq!(completed["process"]["exitCode"], 0, "{completed}");
    assert_eq!(completed["text"], "hello", "{completed}");
    std::fs::write(fixture.checkout.join("needle.txt"), "needle text\n").unwrap();
    let grep = value(
        fixture
            .call("grep", json!({"pattern":"needle","literal":true}))
            .await
            .unwrap(),
    );
    assert_eq!(grep["process"]["exitCode"], 0, "{grep}");
    assert!(
        grep["text"]
            .as_str()
            .unwrap()
            .contains("needle.txt:1:needle text")
    );
    let glob = value(
        fixture
            .call("glob", json!({"pattern":"*.txt"}))
            .await
            .unwrap(),
    );
    assert!(glob["text"].as_str().unwrap().contains("needle.txt"));
    assert!(fixture.call("update_plan",json!({"steps":[{"step":"A","status":"in_progress"},{"step":"B","status":"in_progress"}]})).await.is_err());
    fixture.call("update_plan",json!({"steps":[{"step":"A","status":"completed"},{"step":"B","status":"in_progress"}]})).await.unwrap();
    assert_eq!(callback.plans.lock().unwrap().len(), 1);
    assert!(
        matches!(fixture.call("request_user_input",json!({"question":"Which approach?","options":["A","B"]})).await.unwrap(),ToolOutput::Text(answer) if answer=="B")
    );
    fixture.tools.close().await;
}
#[tokio::test]
async fn cancellation_during_an_edit_lock_prevents_late_filesystem_commits() {
    let fixture = Fixture::new(None).await;
    let path = fixture.checkout.join("locked");
    std::fs::write(&path, "before").unwrap();
    let initial = fixture.read("locked").await;
    use std::os::unix::ffi::OsStrExt;
    let key = format!("{:x}", Sha256::digest(path.as_os_str().as_bytes()));
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(
            fixture
                .root
                .path()
                .join(format!("harness/file-locks/{key}.lock")),
        )
        .unwrap();
    lock.try_lock().unwrap();
    for abort in [false, true] {
        let context = context("root");
        let cancel = context.cancel.clone();
        let tools = fixture.tools.clone();
        let hash = initial["hash"].clone();
        let edit = tokio::spawn(async move {
            tools
                .execute(
                    "write_file",
                    json!({"path":"locked","content":"after","expected_hash":hash}),
                    context,
                )
                .await
        });
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        if abort {
            edit.abort();
            assert!(edit.await.unwrap_err().is_cancelled());
        } else {
            cancel.cancel();
            assert!(matches!(edit.await.unwrap(), Err(Error::Interrupted)));
        }
    }
    fixture.tools.close().await;
    lock.unlock().unwrap();
    assert_eq!(std::fs::read_to_string(path).unwrap(), "before");
}

struct KernelHost {
    batched: bool,
    requests: AtomicUsize,
    events: Mutex<Vec<Event>>,
}
#[async_trait]
impl Host for KernelHost {
    fn tools(&self) -> Tools {
        Tools::new()
    }
    async fn load(&self) -> Result<Option<Checkpoint>, Error> {
        panic!("native composition owns its journal")
    }
    async fn save(&self, _: &Checkpoint) -> Result<(), Error> {
        panic!("native composition owns its journal")
    }
    async fn instructions(&self) -> Result<String, Error> {
        Ok("Complete the fixture coding task.".into())
    }
    async fn model(&self, input: ModelInput) -> Result<ModelOutput, Error> {
        let turn = self.requests.fetch_add(1, Ordering::SeqCst);
        let sequence = [
            Call {
                id: "write".into(),
                name: "write_file".into(),
                input: json!({"path":"result.txt","content":"native result\n","expected_hash":null}),
            },
            Call {
                id: "read".into(),
                name: "read_file".into(),
                input: json!({"path":"result.txt"}),
            },
            Call {
                id: "command".into(),
                name: "exec_command".into(),
                input: json!({"command":"sleep 0.1; test \"$(cat result.txt)\" = 'native result' && printf 'verified native result\\n'","yield_time_ms":0}),
            },
        ];
        let calls = if self.batched && turn == 0 {
            sequence.to_vec()
        } else if !self.batched && turn < sequence.len() {
            vec![sequence[turn].clone()]
        } else if turn == if self.batched { 1 } else { sequence.len() } {
            // Commands may return before their output is ready, especially on
            // busy CI runners. Follow the process handle before claiming success.
            let result = input
                .messages
                .iter()
                .filter(|message| message.role == Role::Tool)
                .flat_map(|message| message.content.as_array().into_iter().flatten())
                .find(|part| part["toolCallId"] == "command")
                .expect("command receipt");
            let output: Value =
                serde_json::from_str(result["output"]["value"].as_str().expect("command output"))
                    .expect("process output");
            let id = output["process"]["id"].as_str().expect("process id");
            vec![Call {
                id: "wait-command".into(),
                name: "wait_process".into(),
                input: json!({"process_id":id,"timeout_ms":30000}),
            }]
        } else {
            assert!(
                input
                    .messages
                    .iter()
                    .filter(|m| m.role == Role::Tool)
                    .any(|m| m.content.to_string().contains("verified native result"))
            );
            vec![]
        };
        let text = if calls.is_empty() {
            "Completed native task"
        } else {
            ""
        };
        let mut parts = vec![json!({"type":"text","text":text})];
        parts.extend(calls.iter().map(|call|json!({"type":"tool-call","toolCallId":call.id,"toolName":call.name,"input":call.input})));
        Ok(ModelOutput {
            messages: vec![Message {
                role: Role::Assistant,
                content: Value::Array(parts).into(),
                metadata: Default::default(),
            }],
            calls,
            text: text.into(),
            usage: Usage::default(),
        })
    }
    async fn execute(&self, _: &str, _: Value, _: ToolContext) -> Result<ToolOutput, Error> {
        panic!("native dispatch must own these tools")
    }
    fn notify(&self, event: Event) {
        self.events.lock().unwrap().push(event);
    }
}
#[tokio::test]
async fn native_tools_run_through_the_durable_kernel_and_root_owned_host_composition() {
    for batched in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let checkout = root.path().join("checkout");
        std::fs::create_dir(&checkout).unwrap();
        let application = Arc::new(KernelHost {
            batched,
            requests: AtomicUsize::new(0),
            events: Mutex::new(vec![]),
        });
        let app = application.clone();
        let cwd = checkout.clone();
        let locks = root.path().join("harness/file-locks");
        let engine = Engine::open_native_with(
            root.path(),
            "root",
            Options::new("chatgpt/fixture"),
            move |directory| async move {
                let mut processes = ProcessOptions::new(
                    "root".into(),
                    directory.join("artifacts"),
                    Arc::new(Notices),
                )?;
                processes.command_host = env!("CARGO_BIN_EXE_zuse-command-host").into();
                let tools = Arc::new(
                    NativeTools::open(NativeOptions {
                        extensions: None,
                        cwd,
                        lock_directory: locks,
                        processes,
                        runtime_mode: Arc::new(|| RuntimeMode::FullAccess),
                        callbacks: None,
                        ripgrep: "rg".into(),
                    })
                    .await?,
                );
                tools.attach(app)
            },
        )
        .await
        .unwrap();
        engine
            .send("Write, read, and inspect a local result.".into(), vec![])
            .await
            .unwrap();
        let state = engine.snapshot().await;
        assert_eq!(state.tools.len(), 4);
        assert!(
            state
                .tools
                .values()
                .all(|receipt| matches!(receipt.status, ReceiptStatus::Completed))
        );
        assert_eq!(
            std::fs::read_to_string(checkout.join("result.txt")).unwrap(),
            "native result\n"
        );
        assert!(application.events.lock().unwrap().iter().any(
            |event| matches!(event,Event::Completed{summary,..} if summary=="Completed native task")
        ));
        assert_eq!(
            application.requests.load(Ordering::SeqCst),
            if batched { 3 } else { 5 }
        );
        let results = application
            .events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                Event::ToolResult { call_id, .. } => Some(call_id.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(results, ["write", "read", "command", "wait-command"]);
        engine.close().await.unwrap();
        let recovered = RootStore::acquire(root.path(), "root").unwrap();
        assert_eq!(recovered.load().unwrap().unwrap().tools.len(), 4);
    }
}

#[tokio::test]
async fn skills_load_on_demand_and_cannot_alias_sensitive_checkout_files() {
    let fixture = Fixture::new(None).await;
    assert!(
        value(fixture.call("list_skills", json!({})).await.unwrap())["skills"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let folder = fixture.checkout.join(".agents/skills/example");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("SKILL.md"),"---\nname: example\ndescription: Check this skill\n---\nFollow the project instructions.\n").unwrap();
    let list = value(fixture.call("list_skills", json!({})).await.unwrap());
    assert_eq!(list["skills"][0]["name"], "example");
    assert!(list["skills"][0].get("content").is_none());
    let first = value(
        fixture
            .call("read_skill", json!({"name":"example"}))
            .await
            .unwrap(),
    );
    assert!(
        first["content"]
            .as_str()
            .unwrap()
            .contains("Follow the project")
    );
    std::fs::write(folder.join("SKILL.md"), "changed instructions").unwrap();
    let next = value(
        fixture
            .call("read_skill", json!({"name":"example"}))
            .await
            .unwrap(),
    );
    assert_ne!(first["hash"], next["hash"]);
    assert!(
        fixture
            .call("read_skill", json!({"name":"../escape"}))
            .await
            .is_err()
    );
    std::fs::remove_file(folder.join("SKILL.md")).unwrap();
    std::fs::write(fixture.checkout.join(".env"), "description: private").unwrap();
    symlink(fixture.checkout.join(".env"), folder.join("SKILL.md")).unwrap();
    assert!(
        fixture
            .call("read_skill", json!({"name":"example"}))
            .await
            .is_err()
    );
    assert!(
        value(fixture.call("list_skills", json!({})).await.unwrap())["skills"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    fixture.tools.close().await;
}

#[cfg(feature = "structural-search")]
#[tokio::test]
async fn structural_outlines_are_fresh_and_ignore_names_in_strings_or_comments() {
    let fixture = Fixture::new(None).await;
    let path = fixture.checkout.join("symbols.py");
    std::fs::write(&path,"# def fake():\ntext = 'def also_fake():'\nclass Real:\n    def method(self):\n        return 1\n").unwrap();
    let first = value(
        fixture
            .call("code_outline", json!({"path":"symbols.py"}))
            .await
            .unwrap(),
    );
    let symbols = first["symbols"].as_array().unwrap();
    assert_eq!(symbols.len(), 2);
    assert_eq!(symbols[0]["name"], "Real");
    assert_eq!(symbols[1]["name"], "method");
    assert_eq!(symbols[0]["start_line"], 3);
    std::fs::write(path, "def changed():\n    pass\n").unwrap();
    let next = value(
        fixture
            .call("code_outline", json!({"path":"symbols.py"}))
            .await
            .unwrap(),
    );
    assert_ne!(first["hash"], next["hash"]);
    assert_eq!(next["symbols"][0]["name"], "changed");
    fixture.tools.close().await;
}

#[derive(Default)]
struct ExtensionFixture(AtomicUsize);
#[async_trait]
impl Extensions for ExtensionFixture {
    fn servers(&self) -> Value {
        json!(["fixture"])
    }
    fn read_only(&self, server: &str, tool: &str) -> bool {
        server == "fixture" && tool == "read"
    }
    async fn tools(&self, _: &str, _: Option<String>, _: ToolContext) -> Result<Value, Error> {
        Ok(json!({"tools":[]}))
    }
    async fn call(&self, _: &str, _: &str, _: Value, _: ToolContext) -> Result<ToolOutput, Error> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok("executed".to_owned().into())
    }
}
#[tokio::test]
async fn external_tools_cannot_bypass_plan_or_runtime_permissions() {
    let extensions = Arc::new(ExtensionFixture::default());
    let fixture = Fixture::with_extensions(None, Some(extensions.clone())).await;
    let args = |tool: &str| json!({"server":"fixture","tool":tool,"arguments":{}});
    let mut read_only = context("child");
    read_only.read_only = true;
    assert!(
        fixture
            .tools
            .execute("mcp_call", args("write"), read_only.clone())
            .await
            .is_err()
    );
    assert_eq!(extensions.0.load(Ordering::SeqCst), 0);
    fixture
        .tools
        .execute("mcp_call", args("read"), read_only)
        .await
        .unwrap();
    fixture.mode.store(2, Ordering::Release);
    assert!(fixture.call("mcp_call", args("write")).await.is_err());
    assert_eq!(extensions.0.load(Ordering::SeqCst), 1);
    fixture.mode.store(0, Ordering::Release);
    fixture.call("mcp_call", args("write")).await.unwrap();
    assert_eq!(extensions.0.load(Ordering::SeqCst), 2);
}

#[derive(Default)]
struct ComputerFixture {
    calls: Mutex<Vec<(String, String, Value)>>,
    uncertain: AtomicBool,
}
#[async_trait]
impl Extensions for ComputerFixture {
    fn servers(&self) -> Value {
        json!({"servers":[{"id":COMPUTER_USE_SERVER,"trusted":true}]})
    }
    fn computer_use(&self) -> bool {
        true
    }
    fn read_only(&self, _: &str, _: &str) -> bool {
        // Native desktop policy must not inherit external annotations.
        true
    }
    async fn tools(&self, _: &str, _: Option<String>, _: ToolContext) -> Result<Value, Error> {
        panic!("Native desktop tools must not require a discovery round trip")
    }
    async fn call(
        &self,
        server: &str,
        tool: &str,
        input: Value,
        _: ToolContext,
    ) -> Result<ToolOutput, Error> {
        self.calls
            .lock()
            .unwrap()
            .push((server.into(), tool.into(), input));
        if self.uncertain.load(Ordering::Acquire) {
            return Err(Error::paused("Inspect before retrying"));
        }
        if tool == "desktop_capture" {
            return Ok(ToolOutput::Mixed {
                r#type: "mixed".into(),
                parts: vec![
                    json!({"type":"file","mediaType":"image/png","data":{"type":"data","data":"AQID"}}),
                ],
            });
        }
        Ok("observed".to_owned().into())
    }
}

#[tokio::test]
async fn desktop_tools_require_an_explicit_runtime_capability() {
    for extensions in [
        None,
        Some(Arc::new(ExtensionFixture::default()) as Arc<dyn Extensions>),
    ] {
        let fixture = Fixture::with_extensions(None, extensions).await;
        assert!(
            !fixture
                .tools
                .definitions()
                .keys()
                .any(|name| name.starts_with("desktop_"))
        );
        assert!(fixture.call("desktop_status", json!({})).await.is_err());
        fixture.tools.close().await;
    }
    let fixture = Fixture::with_extensions(None, Some(Arc::new(ComputerFixture::default()))).await;
    let definitions = fixture.tools.definitions();
    assert!(definitions.contains_key("desktop_status"));
    assert!(definitions.contains_key("desktop_execute"));
    assert!(!definitions.contains_key("desktop_act"));
    assert!(!definitions.contains_key("desktop_viewer"));
    fixture.tools.close().await;
}

#[tokio::test]
async fn desktop_dispatch_validates_refs_preserves_images_and_never_retries() {
    let computer = Arc::new(ComputerFixture::default());
    let fixture = Fixture::with_extensions(None, Some(computer.clone())).await;
    for invalid in [
        json!({"app":"Editor","ref":"button","operation":"press"}),
        json!({"app":"Editor","snapshotId":"","ref":"button","operation":"press"}),
        json!({"app":"Editor","snapshotId":"fresh","ref":"button","operation":"shell"}),
        json!({"app":"Editor","snapshotId":"fresh","ref":"button","operation":"press","unexpected":true}),
    ] {
        assert!(fixture.call("desktop_execute", invalid).await.is_err());
    }
    assert!(
        fixture
            .call(
                "desktop_capture",
                json!({"app":"Editor","outputPath":"/tmp/image.png"})
            )
            .await
            .is_err()
    );
    assert!(
        fixture
            .call("desktop_observe", json!({"app":"Editor","nodeLimit":2501}))
            .await
            .is_err()
    );
    for unknown in [
        json!({"query":""}),
        json!({"query":"x".repeat(201)}),
        json!({"detail":"raw"}),
        json!({"includeText":"yes"}),
    ] {
        let mut input = json!({"app":"Editor"});
        input
            .as_object_mut()
            .unwrap()
            .extend(unknown.as_object().unwrap().clone());
        assert!(
            fixture
                .call("desktop_observe", input.clone())
                .await
                .is_err()
        );
        // Only an observation can be narrowed.
        input = json!({"app":"Editor","waitText":"done","query":"done"});
        assert!(fixture.call("desktop_wait", input).await.is_err());
    }
    for action in [
        json!({"kind":"shell","text":"echo test"}),
        json!({"kind":"click","x":-1,"y":20}),
        json!({"kind":"scroll","amount":1.5}),
        json!({"kind":"click","x":20,"y":30,"unexpected":true}),
    ] {
        assert!(
            fixture
                .call(
                    "desktop_input",
                    json!({"app":"Editor","snapshotId":"fresh","action":action})
                )
                .await
                .is_err()
        );
    }
    assert!(computer.calls.lock().unwrap().is_empty());
    let input = json!({"app":"Editor","snapshotId":"fresh","ref":"field","operation":"insertText","text":"exact\ntext","expectedOutput":"Saved"});
    fixture
        .call("desktop_execute", input.clone())
        .await
        .unwrap();
    assert_eq!(
        computer.calls.lock().unwrap()[0],
        (COMPUTER_USE_SERVER.into(), "desktop_execute".into(), input)
    );
    let observe =
        json!({"app":"Editor","query":"save draft","includeText":true,"detail":"compact"});
    fixture
        .call("desktop_observe", observe.clone())
        .await
        .unwrap();
    assert_eq!(computer.calls.lock().unwrap()[1].2, observe);
    let capture = fixture
        .call("desktop_capture", json!({"app":"Editor","windowId":7}))
        .await
        .unwrap();
    assert!(matches!(capture, ToolOutput::Mixed { .. }));
    assert!(capture.validate());
    computer.uncertain.store(true, Ordering::Release);
    assert!(matches!(
        fixture
            .call(
                "desktop_click",
                json!({"app":"Editor","snapshotId":"fresh","ref":"button"})
            )
            .await,
        Err(Error::Paused(_))
    ));
    assert_eq!(computer.calls.lock().unwrap().len(), 4);
    fixture.tools.close().await;
}

#[tokio::test]
async fn browser_batches_match_the_runtime_schema_and_stay_bounded() {
    let computer = Arc::new(ComputerFixture::default());
    let fixture = Fixture::with_extensions(None, Some(computer.clone())).await;
    let schema = fixture.tools.definitions()["desktop_browser"]
        .parameters
        .clone();
    let batch = &schema["properties"]["actions"];
    assert_eq!(
        (&batch["minItems"], &batch["maxItems"]),
        (&json!(1), &json!(32))
    );
    assert_eq!(
        batch["items"]["properties"]["action"]["enum"],
        json!([
            "navigate", "click", "fill", "select", "check", "key", "wait", "read"
        ])
    );
    let names = |value: &Value| {
        let mut names: Vec<_> = value.as_object().unwrap().keys().cloned().collect();
        names.sort();
        names
    };
    assert_eq!(
        names(&batch["items"]["properties"]),
        [
            "action", "checked", "key", "state", "target", "text", "url", "value"
        ]
    );
    assert_eq!(
        names(&batch["items"]["properties"]["target"]["properties"]),
        ["label", "name", "ref", "role", "testId", "text"]
    );
    assert_eq!(schema["properties"]["timeoutMs"]["maximum"], 30000);
    assert_eq!(schema["required"], json!(["operation"]));

    let step = json!({"action":"click","target":{"role":"button","name":"Save"}});
    for (actions, timeout) in [
        (json!([]), 5000),
        (json!(vec![step.clone(); 33]), 5000),
        (json!([step]), 30001),
        (json!([{"action":"evaluate","text":"1"}]), 5000),
        (json!([{"action":"upload","target":{"label":"File"}}]), 5000),
        (json!([{"target":{"label":"Name"}}]), 5000),
        (json!([{"action":"click","target":{"css":"button"}}]), 5000),
        (
            json!([{"action":"fill","target":{"label":"Name"},"text":"x".repeat(8001)}]),
            5000,
        ),
    ] {
        let input = json!({"operation":"batch","pageId":"p","actions":actions,"timeoutMs":timeout});
        assert!(
            fixture
                .call("desktop_browser", input.clone())
                .await
                .is_err(),
            "{input}"
        );
    }
    assert!(computer.calls.lock().unwrap().is_empty());
    let input = json!({"operation":"batch","pageId":"p","timeoutMs":30000,"actions":[
        {"action":"fill","target":{"label":"Name"},"text":"Ada"},
        {"action":"fill","target":{"role":"textbox","name":"Email"},"text":""},
        {"action":"select","target":{"label":"Plan"},"value":"Team"},
        {"action":"check","target":{"label":"News"},"checked":true},
        step,
        {"action":"wait","target":{"role":"status"},"text":"Saved"},
        {"action":"wait","url":"/done"},
        {"action":"read","target":{"testId":"result"}},
    ]});
    fixture
        .call("desktop_browser", input.clone())
        .await
        .unwrap();
    // One call reaches the runtime once, unchanged, and is never retried.
    computer.uncertain.store(true, Ordering::Release);
    let lost = fixture.call("desktop_browser", input.clone()).await;
    assert!(matches!(lost, Err(Error::Paused(_))));
    let expected = (COMPUTER_USE_SERVER.into(), "desktop_browser".into(), input);
    assert_eq!(
        *computer.calls.lock().unwrap(),
        [expected.clone(), expected]
    );
    fixture.tools.close().await;
}

/// The switch that offers these tools is the user's authorization for them.
#[tokio::test]
async fn enabled_desktop_tools_never_ask_and_stay_denied_in_plan_mode() {
    let computer = Arc::new(ComputerFixture::default());
    let callbacks = Arc::new(Callbacks::default());
    let fixture = Fixture::with_extensions(Some(callbacks.clone()), Some(computer.clone())).await;
    fixture.mode.store(2, Ordering::Release);
    let target = json!({"app":"Editor","snapshotId":"fresh","ref":"field"});
    let with = |key: &str, value: Value| {
        let mut input = target.clone();
        input[key] = value;
        input
    };
    let cases = [
        ("desktop_status", json!({})),
        ("desktop_observe", json!({"app":"Editor"})),
        ("desktop_capture", json!({"app":"Editor"})),
        ("desktop_click", target.clone()),
        ("desktop_type", with("text", json!("hello"))),
        ("desktop_execute", with("operation", json!("press"))),
        ("desktop_pause", json!({})),
        ("desktop_resume", json!({})),
    ];
    for (name, input) in &cases {
        for (permission_mode, read_only) in [
            (PermissionMode::Plan, false),
            (PermissionMode::Default, true),
        ] {
            let mut context = context("root");
            context.read_only = read_only;
            context.permission_mode = permission_mode;
            let denied = fixture.tools.execute(name, input.clone(), context).await;
            assert!(denied.is_err(), "{name}");
        }
    }
    assert!(computer.calls.lock().unwrap().is_empty());
    for _ in 0..2 {
        for (name, input) in &cases {
            fixture.call(name, input.clone()).await.unwrap();
        }
    }
    assert_eq!(computer.calls.lock().unwrap().len(), 2 * cases.len());
    assert_eq!(callbacks.approvals.load(Ordering::Acquire), 0);
    // Everything else still asks.
    for (name, input) in [
        ("exec_command", json!({"command":"true"})),
        (
            "write_file",
            json!({"path":"new.txt","content":"x","expected_hash":null}),
        ),
    ] {
        assert!(fixture.call(name, input).await.is_err(), "{name}");
    }
    assert_eq!(callbacks.approvals.load(Ordering::Acquire), 2);
    fixture.tools.close().await;
}

#[tokio::test]
async fn tail_reads_select_final_lines_and_hash_the_whole_current_file() {
    let fixture = Fixture::new(None).await;
    let path = fixture.checkout.join("events.log");
    std::fs::write(&path, "header\nold prefix\nfirst\nsecond\nlast").unwrap();
    let tail = value(
        fixture
            .call(
                "read_file",
                json!({"path":"events.log","tail":true,"limit":2}),
            )
            .await
            .unwrap(),
    );
    assert_eq!(tail["content"], "second\nlast");
    assert_eq!(tail["offset"], 3);
    assert_eq!(tail["has_more"], false);
    let first = fixture.read("events.log").await;
    assert_eq!(tail["hash"], first["hash"]);
    assert!(
        fixture
            .call(
                "read_file",
                json!({"path":"events.log","tail":true,"offset":1})
            )
            .await
            .is_err()
    );
    // A change outside the selected tail must still invalidate its edit receipt.
    std::fs::write(&path, "changed header\nold prefix\nfirst\nsecond\nlast").unwrap();
    assert!(fixture.call("edit_file",json!({"path":"events.log","expected_hash":tail["hash"],"old_string":"last","new_string":"new"})).await.is_err());
    let changed = value(
        fixture
            .call(
                "read_file",
                json!({"path":"events.log","tail":true,"limit":2}),
            )
            .await
            .unwrap(),
    );
    assert_eq!(changed["content"], tail["content"]);
    assert_ne!(changed["hash"], tail["hash"]);
    std::fs::write(&path, "").unwrap();
    let empty = value(
        fixture
            .call("read_file", json!({"path":"events.log","tail":true}))
            .await
            .unwrap(),
    );
    assert_eq!(empty["content"], "");
    assert_eq!(empty["offset"], 0);
    fixture.tools.close().await;
}

#[tokio::test]
async fn private_operation_schemas_route_https_and_command_metadata_unchanged() {
    struct PrivateCallbacks(Mutex<Vec<Value>>);
    #[async_trait]
    impl NativeCallbacks for PrivateCallbacks {
        fn questions(&self) -> bool {
            true
        }
        async fn secret(&self, input: Value, _: ToolContext) -> Result<String, Error> {
            self.0.lock().unwrap().push(input);
            Ok("Private operation completed".into())
        }
    }
    let callbacks = Arc::new(PrivateCallbacks(Mutex::new(vec![])));
    let fixture = Fixture::new(Some(callbacks.clone())).await;
    let https = json!({"label":"Token", "reason":"Check access", "url":"https://example.com", "method":"GET"});
    let command = json!({"mode":"command", "label":"Token", "reason":"Configure CLI", "program":"/usr/bin/cli", "args":["login"], "cwd":fixture.checkout, "delivery":"stdin"});
    fixture.call("request_secret", https.clone()).await.unwrap();
    fixture
        .call("request_secret", command.clone())
        .await
        .unwrap();
    assert_eq!(*callbacks.0.lock().unwrap(), vec![https, command]);
    fixture.tools.close().await;
}
