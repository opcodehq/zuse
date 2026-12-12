#![cfg(unix)]
use async_trait::async_trait;
use serde_json::{Value, json};
use sha2::Digest;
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
    images: Mutex<std::collections::BTreeMap<String, Image>>,
}
#[async_trait]
impl NativeCallbacks for Callbacks {
    fn attached_image(&self, path: &str) -> Option<Image> {
        self.images.lock().unwrap().get(path).cloned()
    }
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
async fn image_attachments_use_exact_immutable_capabilities_without_widening_file_access() {
    let callbacks = Arc::new(Callbacks::default());
    let fixture = Fixture::new(Some(callbacks.clone())).await;
    let uploaded = fixture.root.path().join("uploaded.png");
    let private = fixture.root.path().join("private.png");
    std::fs::write(&uploaded, b"original attachment").unwrap();
    std::fs::write(&private, b"private replacement").unwrap();
    let path = uploaded.to_string_lossy().into_owned();
    assert!(
        fixture
            .call("read_image", json!({"path":path}))
            .await
            .is_err()
    );
    callbacks.images.lock().unwrap().insert(
        path.clone(),
        Image {
            media_type: "image/png".into(),
            data: "aW1tdXRhYmxlIHNuYXBzaG90".into(),
        },
    );
    // Replacing the registered path with a symlink must not read its target.
    std::fs::remove_file(&uploaded).unwrap();
    symlink(&private, &uploaded).unwrap();
    let mut read_only = context("root");
    read_only.read_only = true;
    read_only.permission_mode = PermissionMode::Plan;
    let output = fixture
        .tools
        .execute("read_image", json!({"path":path}), read_only)
        .await
        .unwrap();
    let ToolOutput::Content { value, .. } = output else {
        panic!("Expected image");
    };
    assert_eq!(value[0].media_type, "image/png");
    assert_eq!(value[0].data.data, "aW1tdXRhYmxlIHNuYXBzaG90");
    assert_eq!(callbacks.approvals.load(Ordering::SeqCst), 0);
    assert!(
        fixture
            .call("read_file", json!({"path":path}))
            .await
            .is_err()
    );
    assert!(
        fixture
            .call("read_image", json!({"path":private}))
            .await
            .is_err()
    );
    // Neither a checkout symlink nor another outside alias inherits authority.
    symlink(&private, fixture.checkout.join("escape.png")).unwrap();
    assert!(
        fixture
            .call("read_image", json!({"path":"escape.png"}))
            .await
            .is_err()
    );
    let alias = fixture.root.path().join("alias.png");
    symlink(&uploaded, &alias).unwrap();
    assert!(
        fixture
            .call("read_image", json!({"path":alias}))
            .await
            .is_err()
    );
    // Sensitive-path approval is still enforced before returning a capability.
    let sensitive = fixture.root.path().join("credentials.png");
    callbacks.images.lock().unwrap().insert(
        sensitive.to_string_lossy().into_owned(),
        Image {
            media_type: "image/png".into(),
            data: "c2Vuc2l0aXZl".into(),
        },
    );
    assert!(
        fixture
            .call("read_image", json!({"path":sensitive}))
            .await
            .is_err()
    );
    assert_eq!(callbacks.approvals.load(Ordering::SeqCst), 1);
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
