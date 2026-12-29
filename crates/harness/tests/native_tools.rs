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
    /// Whether the last request said that it reaches keys.
    sensitive: AtomicBool,
    plans: Mutex<Vec<Vec<PlanStep>>>,
    images: Mutex<std::collections::BTreeMap<String, Image>>,
    files: Mutex<std::collections::BTreeMap<String, Image>>,
}
#[async_trait]
impl NativeCallbacks for Callbacks {
    fn attached_image(&self, path: &str) -> Option<Image> {
        self.images.lock().unwrap().get(path).cloned()
    }
    fn attached_file(&self, path: &str) -> Option<Image> {
        self.files.lock().unwrap().get(path).cloned()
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
    async fn approve(&self, request: ApprovalRequest, _: ToolContext) -> Result<bool, Error> {
        self.sensitive.store(request.sensitive, Ordering::SeqCst);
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
                linked: Vec::new(),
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
/// Two pages: positioned text, then a drawing with no text.
fn sample_pdf() -> Vec<u8> {
    let stream = |body: &str| format!("<< /Length {} >>\nstream\n{body}\nendstream", body.len());
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 200] /Contents 4 0 R /Resources << /Font << /F1 7 0 R >> >> >>".to_owned(),
        stream("BT /F1 20 Tf 20 150 Td (Monthly) Tj 90 0 Td (usage) Tj -90 -40 Td [(Paral) -20 (lel)] TJ ET"),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 200] /Contents 6 0 R /Resources << >> >>".to_owned(),
        stream("1 0 0 rg 0 0 400 200 re f"),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_owned(),
    ];
    let mut pdf = "%PDF-1.4\n".to_owned();
    let mut offsets = vec![];
    for (index, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf += &format!("{} 0 obj\n{object}\nendobj\n", index + 1);
    }
    let xref = pdf.len();
    pdf += &format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    for offset in offsets {
        pdf += &format!("{offset:010} 00000 n \n");
    }
    pdf += &format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
        objects.len() + 1
    );
    pdf.into_bytes()
}
#[tokio::test]
async fn pdfs_and_attached_files_are_readable_without_widening_file_access() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    let callbacks = Arc::new(Callbacks::default());
    let fixture = Fixture::new(Some(callbacks.clone())).await;
    std::fs::write(fixture.checkout.join("report.pdf"), sample_pdf()).unwrap();
    let uploaded = fixture.root.path().join("deck.pdf");
    std::fs::write(&uploaded, sample_pdf()).unwrap();
    assert!(
        fixture
            .call("read_pdf", json!({"path":uploaded}))
            .await
            .is_err()
    );
    let attach = |path: &std::path::Path, bytes: &[u8]| {
        callbacks.files.lock().unwrap().insert(
            path.to_string_lossy().into_owned(),
            Image {
                media_type: "application/octet-stream".into(),
                data: STANDARD.encode(bytes),
                path: None,
            },
        );
    };
    attach(&uploaded, &sample_pdf());
    std::fs::remove_file(&uploaded).unwrap();
    for path in [json!("report.pdf"), json!(uploaded)] {
        let result = value(
            fixture
                .call("read_pdf", json!({"path":path}))
                .await
                .unwrap(),
        );
        assert_eq!(result["total_pages"], 2);
        assert_eq!(result["next_page"], Value::Null);
        assert_eq!(result["pages"][0]["text"], "Monthly usage\nParallel");
        assert_eq!(result["pages_without_text"], json!([2]));
        let ToolOutput::Content { value, .. } = fixture
            .call("read_image", json!({"path":path,"page":2}))
            .await
            .unwrap()
        else {
            panic!("Expected a page image");
        };
        assert_eq!(value[0].media_type, "image/png");
        assert!(
            STANDARD
                .decode(&value[0].data.data)
                .unwrap()
                .starts_with(b"\x89PNG")
        );
    }
    let first = value(
        fixture
            .call("read_pdf", json!({"path":uploaded,"page_count":1}))
            .await
            .unwrap(),
    );
    assert_eq!(first["next_page"], 2);
    for (tool, input) in [
        ("read_pdf", json!({"path":uploaded,"start_page":3})),
        ("read_image", json!({"path":uploaded,"page":3})),
        ("read_file", json!({"path":uploaded})),
    ] {
        assert!(fixture.call(tool, input).await.is_err());
    }
    let notes = fixture.root.path().join("notes.txt");
    attach(&notes, b"one\ntwo");
    assert_eq!(
        fixture.read(&notes.to_string_lossy()).await["content"],
        "one\ntwo"
    );
    // Any other file type points the model at the shell.
    attach(&notes, b"PK\x03\x04\xff\x00");
    let refused = fixture
        .call("read_file", json!({"path":notes}))
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("exec_command"), "{refused}");
    attach(&notes, b"%PDF-1.4 damaged");
    assert!(
        fixture
            .call("read_pdf", json!({"path":notes}))
            .await
            .is_err()
    );
    // Reading an attachment grants no write access to its path.
    assert!(
        fixture
            .call(
                "write_file",
                json!({"path":notes,"content":"changed","expected_hash":null})
            )
            .await
            .is_err()
    );
    // A checkout file is always read fresh, even if it was also attached.
    let tracked = fixture.checkout.join("tracked.txt");
    std::fs::write(&tracked, "current").unwrap();
    attach(&tracked, b"stale");
    assert_eq!(
        fixture.read(&tracked.to_string_lossy()).await["content"],
        "current"
    );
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
            path: None,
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
            path: None,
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
        linked: Vec::new(),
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

/// The host answers Full access itself unless it hears that keys are involved,
/// and a patch carries no path it could check.
#[tokio::test]
async fn a_patch_that_reaches_keys_says_so_when_it_asks() {
    let callbacks = Arc::new(Callbacks::default());
    let fixture = Fixture::new(Some(callbacks.clone())).await;
    fixture.mode.store(2, Ordering::Release);
    for (file, sensitive) in [("a.txt", false), (".env", true)] {
        let patch = format!("*** Begin Patch\n*** Add File: {file}\n+A=1\n*** End Patch");
        let applied = fixture.call("apply_patch", json!({"patch": patch})).await;
        assert!(applied.is_err());
        assert_eq!(
            callbacks.sensitive.load(Ordering::SeqCst),
            sensitive,
            "{file}"
        );
    }
    assert_eq!(callbacks.approvals.load(Ordering::SeqCst), 2);
    fixture.tools.close().await;
}

#[tokio::test]
async fn apply_patch_supports_multi_file_add_update_move_delete_and_preflight_validation() {
    let fixture = Fixture::new(None).await;
    std::fs::write(fixture.checkout.join("a.txt"), "one\ntwo\nthree\n").unwrap();
    std::fs::write(fixture.checkout.join("old.txt"), "keep\nremove\n").unwrap();
    std::fs::write(fixture.checkout.join("gone.txt"), "bye\n").unwrap();

    let patch = "\
*** Begin Patch
*** Add File: sub/new.txt
+hello
+world
*** Update File: a.txt
@@
 one
-two
+TWO
 three
*** Update File: old.txt
*** Move to: moved.txt
@@
 keep
-remove
+kept
*** Delete File: gone.txt
*** End Patch";

    let res = value(
        fixture
            .call("apply_patch", json!({"patch": patch}))
            .await
            .unwrap(),
    );
    assert_eq!(res["applied"], 4);
    assert_eq!(
        std::fs::read_to_string(fixture.checkout.join("sub/new.txt")).unwrap(),
        "hello\nworld\n"
    );
    assert_eq!(
        std::fs::read_to_string(fixture.checkout.join("a.txt")).unwrap(),
        "one\nTWO\nthree\n"
    );
    assert!(!fixture.checkout.join("old.txt").exists());
    assert_eq!(
        std::fs::read_to_string(fixture.checkout.join("moved.txt")).unwrap(),
        "keep\nkept\n"
    );
    assert!(!fixture.checkout.join("gone.txt").exists());

    // Preflight failure on a later file must not mutate earlier files.
    let bad_patch = "\
*** Begin Patch
*** Add File: should_not_exist.txt
+nope
*** Update File: a.txt
@@
 nonexistent_line
-TWO
+THREE
*** End Patch";
    assert!(
        fixture
            .call("apply_patch", json!({"patch": bad_patch}))
            .await
            .is_err()
    );
    assert!(!fixture.checkout.join("should_not_exist.txt").exists());

    // Traversal outside checkout is rejected.
    let escape_patch = "\
*** Begin Patch
*** Add File: ../escape.txt
+bad
*** End Patch";
    assert!(
        fixture
            .call("apply_patch", json!({"patch": escape_patch}))
            .await
            .is_err()
    );

    // Sensitive files inside a patch still require approval even in FullAccess.
    let sensitive_patch = "\
*** Begin Patch
*** Add File: .env
+SECRET=1
*** End Patch";
    assert!(
        fixture
            .call("apply_patch", json!({"patch": sensitive_patch}))
            .await
            .is_err()
    );
    assert!(!fixture.checkout.join(".env").exists());

    fixture.tools.close().await;
}
