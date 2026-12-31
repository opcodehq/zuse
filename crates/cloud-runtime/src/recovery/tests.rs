use super::*;
use serde_json::json;
use std::collections::HashMap;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
#[derive(Default)]
struct Memory {
    bytes: Mutex<HashMap<String, Vec<u8>>>,
    order: Mutex<Vec<String>>,
    fail_after: AtomicUsize,
    corrupt_reads: AtomicBool,
    reads: AtomicUsize,
}
#[async_trait]
impl Objects for Memory {
    async fn get(&self, name: &str) -> Result<Vec<u8>> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        let mut bytes = self
            .bytes
            .lock()
            .unwrap()
            .get(name)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("missing"))?;
        if name != "manifest" && self.corrupt_reads.load(Ordering::SeqCst) {
            bytes[20] ^= 1;
        }
        Ok(bytes)
    }
    async fn put(&self, name: &str, bytes: &[u8]) -> Result<()> {
        let mut order = self.order.lock().unwrap();
        if self.fail_after.load(Ordering::SeqCst) > 0
            && order.len() >= self.fail_after.load(Ordering::SeqCst)
        {
            anyhow::bail!("interrupted")
        }
        let mut objects = self.bytes.lock().unwrap();
        if let Some(prior) = objects.get(name) {
            ensure!(prior == bytes, "immutable");
        } else {
            objects.insert(name.into(), bytes.into());
        }
        order.push(name.into());
        Ok(())
    }
}
fn binding() -> Binding {
    Binding {
        operation_id: "operation".into(),
        workspace_id: "workspace".into(),
        chat_id: "thread".into(),
        session_id: "session".into(),
        rust_storage: Some(RustStorage {
            database: "orgs/workspace/account/docs.sqlite3".into(),
            account_id: "account".into(),
            storage_incarnation_id: "original-storage".into(),
        }),
    }
}
fn key() -> Key {
    Key::parse(&URL_SAFE_NO_PAD.encode([9; 32])).unwrap()
}
fn layout(base: &Path) -> Layout {
    let home = base.join("home");
    let data = base.join("data");
    let repositories = base.join("repositories");
    for path in [&home, &data, &repositories] {
        std::fs::create_dir_all(path).unwrap();
    }
    Layout {
        data,
        repositories,
        work: home.join(".zuse-recovery/operation"),
        home,
    }
}
fn put(path: &Path, bytes: impl AsRef<[u8]>) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}
fn chat(id: &str) -> zuse_protocol::Chat {
    serde_json::from_value(json!({"id":id,"deviceId":"original-device","title":"Retained conversation","archived":true,"cwd":"/home/repos/project","branch":"feature","checkoutId":null,"config":null,"lastMessagePreview":null,"lastMessageAt":null,"createdAt":"2026-10-23T00:00:00Z"})).unwrap()
}
fn message(index: usize) -> zuse_doc::SessionMessageEntry {
    serde_json::from_value(json!({"id":format!("message-{index}"),"role":"assistant","createdAt":index,"deviceId":"original-device","parts":[{"id":format!("part-{index}"),"kind":"text","text":format!("Retained message {index}") }]})).unwrap()
}
fn seed(layout: &Layout) -> rusqlite::Connection {
    let binding = binding();
    let database = layout
        .data
        .join(&binding.rust_storage.as_ref().unwrap().database);
    std::fs::create_dir_all(database.parent().unwrap()).unwrap();
    let db = rusqlite::Connection::open(&database).unwrap();
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; CREATE TABLE snapshots(doc_id TEXT PRIMARY KEY,bytes BLOB); CREATE TABLE zuse_cloud_storage_identity(singleton INTEGER PRIMARY KEY,workspace_id TEXT,account_id TEXT,storage_incarnation_id TEXT); INSERT INTO zuse_cloud_storage_identity VALUES(1,'workspace','account','original-storage'); CREATE TABLE processed_commands(command_id TEXT PRIMARY KEY); INSERT INTO processed_commands VALUES('already-executed');").unwrap();
    let mut registry = zuse_doc::RegistryDoc::new("original-device");
    registry.set_local_only(true);
    registry.upsert_chat(&chat("thread")).unwrap();
    registry.upsert_chat(&chat("session")).unwrap();
    db.execute(
        "INSERT INTO snapshots VALUES(?1,?2)",
        rusqlite::params![zuse_doc::REGISTRY_DOC_ID, registry.to_bytes().unwrap()],
    )
    .unwrap();
    let session = zuse_doc::SessionDoc::init("session").unwrap();
    for i in 0..350 {
        session.push_message(&message(i)).unwrap();
    }
    session.set_queue_paused(true).unwrap();
    db.execute(
        "INSERT INTO snapshots VALUES('session',?1)",
        [session.export_snapshot().unwrap()],
    )
    .unwrap();
    put(
        &layout.data.join("journals/root.json"),
        br#"{"pending_calls":["uncertain-tool"],"receipts":{"uncertain-tool":"started"}}"#,
    );
    put(
        &layout.data.join("uploads/attachment.bin"),
        b"original attachment",
    );
    for name in [
        "cloud-runtime-identity.json",
        "cloud-runtime-supervision.json",
        "cloud-runtime-supervisor-recovery.json",
        "cloud-runtime-supervisor-repairs.json",
        "cloud-runtime-supervisor-recreation.json",
        ".runtime-recreation/environment.json",
        "session.json",
        "model-accounts/key",
        "rust-runtime-storage.json",
        "account/session.json",
        "orgs/workspace/account/managed-access/identity.json",
        "orgs/workspace/account/pairing/peers.json",
        "orgs/workspace/account/relay-access.json",
        "orgs/workspace/account/browser-access-token",
    ] {
        put(&layout.data.join(name), b"OBSOLETE_ACCOUNT_CREDENTIAL");
    }
    put(
        &layout.repositories.join("project/.env"),
        b"RETAINED_USER_ENV=yes",
    );
    put(
        &layout.repositories.join("project/untracked.txt"),
        b"untracked work",
    );
    put(
        &layout
            .home
            .join(".claude/projects/project/native-session.jsonl"),
        b"original native continuation",
    );
    put(
        &layout.home.join(".codex/sessions/thread.jsonl"),
        b"original codex continuation",
    );
    put(
        &layout.home.join(".codex/auth.json"),
        b"REUSABLE_PROVIDER_CREDENTIAL",
    );
    let agy = layout.home.join(".gemini/antigravity-cli");
    put(&agy.join("conversations/thread.db"), b"original agy steps");
    put(&agy.join("brain/thread/task.md"), b"original agy plan");
    put(
        &agy.join("antigravity-oauth-token"),
        b"REUSABLE_PROVIDER_CREDENTIAL",
    );
    std::fs::create_dir_all(layout.data.join(".runtime-memory")).unwrap();
    let socket =
        std::os::unix::net::UnixListener::bind(layout.data.join(".runtime-memory/wake.sock"))
            .unwrap();
    drop(socket); // Retained stale socket after a process-loss recovery.
    std::fs::create_dir_all(layout.data.join(".runtime-supervision")).unwrap();
    let socket = std::os::unix::net::UnixListener::bind(
        layout.data.join(".runtime-supervision/control.sock"),
    )
    .unwrap();
    drop(socket);
    db
}
fn session(data: &Path) -> zuse_doc::SessionDoc {
    let db =
        rusqlite::Connection::open(data.join(binding().rust_storage.unwrap().database)).unwrap();
    let bytes: Vec<u8> = db
        .query_row(
            "SELECT bytes FROM snapshots WHERE doc_id='session'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let raw = loro::LoroDoc::new();
    raw.import(&bytes).unwrap();
    zuse_doc::SessionDoc::from_doc(raw)
}
#[tokio::test]
async fn full_native_wal_round_trip_retains_history_journals_work_and_fresh_identity() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().join("machine");
    let layout = layout(&base);
    let db = seed(&layout);
    use std::os::unix::ffi::OsStringExt;
    let raw_name = std::ffi::OsString::from_vec(b"non-utf8-\xff".to_vec());
    put(&layout.repositories.join(&raw_name), b"original file bytes");
    let mut random = vec![0; CHUNK + 200000];
    OsRng.fill_bytes(&mut random);
    put(&layout.repositories.join("project/random.bin"), &random);
    fn git(path: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .arg("-c")
            .arg("core.hooksPath=/dev/null")
            .arg("-C")
            .arg(path)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().into()
    }
    let project = layout.repositories.join("project");
    git(&project, &["init", "--initial-branch=main"]);
    git(&project, &["config", "user.name", "Archive Test"]);
    git(
        &project,
        &["config", "user.email", "archive@example.invalid"],
    );
    put(&project.join("tracked.txt"), b"base");
    put(&project.join("deleted.txt"), b"delete this");
    put(&project.join(".gitignore"), b".env\n");
    git(
        &project,
        &["add", "tracked.txt", "deleted.txt", ".gitignore"],
    );
    git(&project, &["commit", "-m", "Retained base"]);
    git(&project, &["checkout", "-b", "preserved-feature"]);
    git(&project, &["tag", "retained-v1"]);
    put(&project.join("tracked.txt"), b"original modifications");
    std::fs::remove_file(project.join("deleted.txt")).unwrap();
    let side = layout.repositories.join("second");
    git(
        &project,
        &[
            "worktree",
            "add",
            "-b",
            "independent-worktree",
            side.to_str().unwrap(),
        ],
    );
    let original_head = git(&project, &["rev-parse", "HEAD"]);
    let helper = Recovery::acquire(binding(), layout.clone(), key()).unwrap();
    let objects = Memory::default();
    let manifest = helper.backup(&objects).await.unwrap();
    assert!(manifest.chunks.len() > 1);
    assert_eq!(objects.order.lock().unwrap().last().unwrap(), "manifest");
    assert_eq!(
        objects.reads.load(Ordering::SeqCst),
        0,
        "the guest must work with the original write-only upload capability"
    );
    let verifier_layout = super::tests::layout(&temp.path().join("control-plane-verifier"));
    let verifier = Recovery::acquire(binding(), verifier_layout.clone(), key()).unwrap();
    verifier.verify(&objects).await.unwrap();
    assert!(verifier_layout.work.join("verified").exists());
    let stage = verifier_layout.work.join("remote-verification");
    assert!(stage.join("data").is_dir());
    assert!(
        !stage.join("repositories").exists(),
        "verification validates repositories without writing them to scratch"
    );
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(
        // The capture's own copy is removed once chunked; read the verified download.
        File::open(verifier_layout.work.join("remote-verification.tar.gz")).unwrap(),
    ));
    let names: Vec<_> = archive
        .entries()
        .unwrap()
        .map(|e| e.unwrap().path().unwrap().to_string_lossy().into_owned())
        .collect();
    assert!(!names.iter().any(|p| p.contains(".runtime-memory")
        || p.contains(".runtime-supervision")
        || p.contains("cloud-runtime-supervision")
        || p.contains("cloud-runtime-supervisor-recovery")
        || p.contains("cloud-runtime-supervisor-repairs")
        || p.contains("cloud-runtime-supervisor-recreation")
        || p.contains(".runtime-recreation")
        || p.contains("cloud-runtime-identity")
        || p.contains("model-accounts")
        || p == "codex/auth.json"
        || p.contains("oauth-token")
        || p.contains("/managed-access/")
        || p.contains("/pairing/")
        || p.contains("account/session.json")
        || p.ends_with("/browser-access-token")));
    drop(helper);
    drop(db);
    std::fs::rename(&base, temp.path().join("retired-machine")).unwrap();
    let target = super::tests::layout(&base);
    put(
        &target.data.join("cloud-runtime-identity.json"),
        b"FRESH_AUTHORITY_IDENTITY",
    );
    put(
        &target.repositories.join("image-file"),
        b"prepared image content",
    );
    let restored = Recovery::acquire(binding(), target.clone(), key()).unwrap();
    restored.restore(&objects).await.unwrap();
    assert_eq!(
        std::fs::read(target.data.join("cloud-runtime-identity.json")).unwrap(),
        b"FRESH_AUTHORITY_IDENTITY"
    );
    assert_eq!(
        std::fs::read(target.repositories.join(&raw_name)).unwrap(),
        b"original file bytes"
    );
    assert!(!target.data.join("model-accounts").exists());
    assert!(!target.home.join(".codex/auth.json").exists());
    let agy = target.home.join(".gemini/antigravity-cli");
    assert_eq!(
        std::fs::read(agy.join("conversations/thread.db")).unwrap(),
        b"original agy steps"
    );
    assert_eq!(
        std::fs::read(agy.join("brain/thread/task.md")).unwrap(),
        b"original agy plan"
    );
    assert!(!agy.join("antigravity-oauth-token").exists());
    assert_eq!(
        std::fs::read(target.repositories.join("project/random.bin")).unwrap(),
        random
    );
    let project = target.repositories.join("project");
    assert_eq!(git(&project, &["rev-parse", "HEAD"]), original_head);
    assert_eq!(
        git(&project, &["branch", "--show-current"]),
        "preserved-feature"
    );
    assert_eq!(
        git(&target.repositories.join("second"), &["rev-parse", "HEAD"]),
        original_head
    );
    assert_eq!(git(&project, &["rev-parse", "retained-v1"]), original_head);
    let diff = git(&project, &["diff", "--name-only"]);
    assert!(diff.contains("tracked.txt") && diff.contains("deleted.txt"));
    assert_eq!(
        std::fs::read(target.repositories.join("project/.env")).unwrap(),
        b"RETAINED_USER_ENV=yes"
    );
    assert_eq!(
        std::fs::read(target.data.join("uploads/attachment.bin")).unwrap(),
        b"original attachment"
    );
    assert!(
        target
            .repositories
            .join(".zuse-archive/operation/previous/image-file")
            .exists()
    );
    let doc = session(&target.data);
    assert_eq!(doc.read_entries().unwrap().len(), 350);
    assert_eq!(doc.queue_paused(), Some(true));
    doc.push_message(&message(350)).unwrap();
    assert_eq!(doc.chat_id().as_deref(), Some("session"));
    assert_eq!(doc.read_entries().unwrap().len(), 351);
    let database =
        rusqlite::Connection::open(target.data.join(binding().rust_storage.unwrap().database))
            .unwrap();
    let claims: i64 = database
        .query_row(
            "SELECT count(*) FROM processed_commands WHERE command_id='already-executed'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(claims, 1);
    database
        .execute(
            "UPDATE snapshots SET bytes=?1 WHERE doc_id='session'",
            [doc.export_snapshot().unwrap()],
        )
        .unwrap();
    assert!(
        std::fs::read_to_string(target.data.join("journals/root.json"))
            .unwrap()
            .contains("uncertain-tool")
    );
    restored.restore(&objects).await.unwrap();
    assert_eq!(session(&target.data).read_entries().unwrap().len(), 351);
}
#[tokio::test]
async fn interrupted_upload_reuses_ciphertext_and_corruption_cannot_verify_or_replace_data() {
    let temp = tempfile::tempdir().unwrap();
    let layout = layout(temp.path());
    let _db = seed(&layout);
    let helper = Recovery::acquire(binding(), layout.clone(), key()).unwrap();
    let objects = Memory::default();
    objects.fail_after.store(1, Ordering::SeqCst);
    assert!(helper.backup(&objects).await.is_err());
    assert!(!objects.bytes.lock().unwrap().contains_key("manifest"));
    let original = objects.bytes.lock().unwrap().clone();
    objects.fail_after.store(0, Ordering::SeqCst);
    let _manifest = helper.backup(&objects).await.unwrap();
    for (k, v) in original {
        assert_eq!(objects.bytes.lock().unwrap()[&k], v);
    }
    helper.verify(&objects).await.unwrap();
    objects.corrupt_reads.store(true, Ordering::SeqCst);
    assert!(
        helper.verify(&objects).await.is_err(),
        "verification must reread remote objects after a retry"
    );
    drop(helper);
    let target = super::tests::layout(&temp.path().join("replacement"));
    let restore = Recovery::acquire(binding(), target.clone(), key()).unwrap();
    assert!(restore.restore(&objects).await.is_err());
    assert!(
        !target
            .data
            .join(binding().rust_storage.unwrap().database)
            .exists()
    );
}
#[tokio::test]
async fn storage_lock_and_existing_database_prevent_capture_or_replacement() {
    let temp = tempfile::tempdir().unwrap();
    let layout = layout(temp.path());
    let db = seed(&layout);
    let helper = Recovery::acquire(binding(), layout.clone(), key()).unwrap();
    assert!(Recovery::acquire(binding(), layout.clone(), key()).is_err());
    let objects = Memory::default();
    helper.backup(&objects).await.unwrap();
    let before = file_digest(&layout.data.join(binding().rust_storage.unwrap().database)).unwrap();
    assert!(helper.restore(&objects).await.is_err());
    assert_eq!(
        file_digest(&layout.data.join(binding().rust_storage.unwrap().database)).unwrap(),
        before
    );
    drop(db);
}
/// Prod 2026-12-30: one link that left its folder, such as a Python
/// environment's interpreter, made every backup of the computer fail.
#[tokio::test]
async fn links_that_leave_their_folder_are_kept_and_never_followed() {
    use std::os::unix::fs::symlink;
    let temp = tempfile::tempdir().unwrap();
    let source = layout(&temp.path().join("source"));
    let _db = seed(&source);
    let outside = temp.path().join("outside");
    put(&outside.join("secret"), b"never in a backup");
    let bin = source.repositories.join("project/.venv/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let links = [
        ("python", PathBuf::from("/usr/bin/python3")),
        ("up", PathBuf::from("../../../../../outside")),
        ("missing", PathBuf::from("/nowhere/at/all")),
        ("folder", outside.clone()),
    ];
    for (name, target) in &links {
        symlink(target, bin.join(name)).unwrap();
    }
    symlink(&outside, source.data.join("uploads/elsewhere")).unwrap();
    let objects = Memory::default();
    let backup = Recovery::acquire(binding(), source, key()).unwrap();
    backup.backup(&objects).await.unwrap();

    let checker = layout(&temp.path().join("server"));
    let server = Recovery::acquire(binding(), checker.clone(), key()).unwrap();
    server.verify(&objects).await.unwrap();
    let checked = checker.work.join("remote-verification/data/uploads");
    assert!(checked.join("attachment.bin").is_file());
    assert!(
        std::fs::symlink_metadata(checked.join("elsewhere")).is_err(),
        "our server never holds a link out of a backup"
    );
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(
        File::open(checker.work.join("remote-verification.tar.gz")).unwrap(),
    ));
    assert!(archive.entries().unwrap().all(|entry| {
        let entry = entry.unwrap();
        let path = entry.path().unwrap().into_owned();
        !path.ends_with("secret")
    }));

    let target = layout(&temp.path().join("replacement"));
    let restore = Recovery::acquire(binding(), target.clone(), key()).unwrap();
    restore.restore(&objects).await.unwrap();
    let bin = target.repositories.join("project/.venv/bin");
    for (name, to) in &links {
        assert_eq!(&std::fs::read_link(bin.join(name)).unwrap(), to);
    }
    assert_eq!(
        std::fs::read(outside.join("secret")).unwrap(),
        b"never in a backup"
    );
}
#[tokio::test]
async fn interrupted_install_retries_without_rewinding_installed_or_newer_work() {
    let temp = tempfile::tempdir().unwrap();
    let source = layout(&temp.path().join("source"));
    let _db = seed(&source);
    let backup = Recovery::acquire(binding(), source, key()).unwrap();
    let objects = Memory::default();
    backup.backup(&objects).await.unwrap();
    let target = layout(&temp.path().join("replacement"));
    let conflict = target.home.join(".claude/projects/.zuse-archive");
    std::fs::create_dir_all(conflict.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(temp.path(), &conflict).unwrap();
    let restore = Recovery::acquire(binding(), target.clone(), key()).unwrap();
    assert!(restore.restore(&objects).await.is_err());
    assert_eq!(session(&target.data).read_entries().unwrap().len(), 350);
    assert!(!target.work.join("restored").exists());
    put(
        &target.repositories.join("project/untracked.txt"),
        b"newer work after interrupted install",
    );
    drop(restore);
    std::fs::remove_file(conflict).unwrap();
    let retry = Recovery::acquire(binding(), target.clone(), key()).unwrap();
    retry.restore(&objects).await.unwrap();
    assert_eq!(
        std::fs::read(target.repositories.join("project/untracked.txt")).unwrap(),
        b"newer work after interrupted install"
    );
    assert_eq!(session(&target.data).read_entries().unwrap().len(), 350);
}
#[tokio::test]
async fn wrong_original_storage_identity_is_never_published() {
    let temp = tempfile::tempdir().unwrap();
    let layout = layout(temp.path());
    let _db = seed(&layout);
    let mut wrong = binding();
    wrong.rust_storage.as_mut().unwrap().account_id = "other-account".into();
    let helper = Recovery::acquire(wrong, layout, key()).unwrap();
    let objects = Memory::default();
    assert!(helper.backup(&objects).await.is_err());
    assert!(objects.bytes.lock().unwrap().is_empty());
}
#[tokio::test]
async fn imports_original_python_tar_and_node_cipher_without_initializing_a_rust_database() {
    use std::process::{Command, Stdio};
    let temp = tempfile::tempdir().unwrap();
    let source = layout(&temp.path().join("legacy"));
    let db = rusqlite::Connection::open(source.data.join("zuse.sqlite")).unwrap();
    db.execute_batch("CREATE TABLE chats(id TEXT);CREATE TABLE sessions(id TEXT,provider_id TEXT);INSERT INTO chats VALUES('thread');INSERT INTO sessions VALUES('session','codex');").unwrap();
    drop(db);
    put(
        &source.data.join("legacy-attachment.bin"),
        b"legacy user attachment",
    );
    put(&source.repositories.join(".env"), b"LEGACY_USER_ENV=yes");
    let archive = temp.path().join("legacy.tar.gz");
    let output=Command::new("python3").args(["-c","import sys,tarfile\nwith tarfile.open(sys.argv[1],'w:gz') as t:\n t.add(sys.argv[2],arcname='data')\n t.add(sys.argv[3],arcname='repositories')"]).arg(&archive).arg(&source.data).arg(&source.repositories).output().unwrap();
    assert!(output.status.success());
    let script = r#"const c=require('node:crypto'),fs=require('node:fs');const p=fs.readFileSync(process.argv[1]);const iv=Buffer.alloc(12,5),x=c.createCipheriv('aes-256-gcm',Buffer.alloc(32,9),iv);x.setAAD(Buffer.from('zuse-workspace-archive-v1\nworkspace\noperation\n0'));process.stdout.write(Buffer.concat([iv,x.update(p),x.final(),x.getAuthTag()]).toString('base64'));"#;
    let output = Command::new("node")
        .args(["-e", script])
        .arg(&archive)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(output.status.success());
    let hash = digest(&output.stdout);
    let manifest = ArchiveManifest {
        version: 1,
        workspace_id: "workspace".into(),
        operation_id: "operation".into(),
        chat_id: "thread".into(),
        session_id: "session".into(),
        chunks: vec![hash.clone()],
        archive_sha256: file_digest(&archive).unwrap(),
    };
    let objects = Memory::default();
    objects.bytes.lock().unwrap().insert(hash, output.stdout);
    objects
        .bytes
        .lock()
        .unwrap()
        .insert("manifest".into(), serde_json::to_vec(&manifest).unwrap());
    let mut legacy = binding();
    legacy.rust_storage = None;
    let target = layout(&temp.path().join("replacement"));
    let helper = Recovery::acquire(legacy, target.clone(), key()).unwrap();
    helper.restore(&objects).await.unwrap();
    assert_eq!(
        std::fs::read(target.data.join("legacy-attachment.bin")).unwrap(),
        b"legacy user attachment"
    );
    assert!(!target.data.join("docs.sqlite3").exists());
    assert_eq!(
        std::fs::read(target.repositories.join(".env")).unwrap(),
        b"LEGACY_USER_ENV=yes"
    );
}

#[tokio::test]
async fn replacement_with_another_runtime_database_is_left_untouched() {
    let temp = tempfile::tempdir().unwrap();
    let source = layout(&temp.path().join("source"));
    let _db = seed(&source);
    let helper = Recovery::acquire(binding(), source, key()).unwrap();
    let objects = Memory::default();
    helper.backup(&objects).await.unwrap();
    let target = layout(&temp.path().join("replacement"));
    let other = target.data.join("orgs/other/account/docs.sqlite3");
    put(&other, b"authoritative other runtime");
    put(&target.repositories.join("unrelated.txt"), b"keep this");
    let helper = Recovery::acquire(binding(), target.clone(), key()).unwrap();
    assert!(helper.restore(&objects).await.is_err());
    assert_eq!(
        std::fs::read(other).unwrap(),
        b"authoritative other runtime"
    );
    assert_eq!(
        std::fs::read(target.repositories.join("unrelated.txt")).unwrap(),
        b"keep this"
    );
    assert!(!target.repositories.join("project").exists());
}

#[tokio::test]
async fn populated_restored_storage_requires_matching_authority_and_installation_receipts() {
    let temp = tempfile::tempdir().unwrap();
    let source = layout(&temp.path().join("source"));
    let db = seed(&source);
    let objects = Memory::default();
    let capture = Recovery::acquire(binding(), source, key()).unwrap();
    let manifest = capture.backup(&objects).await.unwrap();
    drop(capture);
    drop(db);
    let target = layout(&temp.path().join("target"));
    let restore = Recovery::acquire(binding(), target.clone(), key()).unwrap();
    restore.restore(&objects).await.unwrap();
    let original = binding();
    let native = original.rust_storage.as_ref().unwrap();
    let database = target.data.join(&native.database);
    let grant = RestoreEnrollment {
        receipt: RestoreReceipt {
            binding: original.clone(),
            archive_sha256: manifest.archive_sha256,
        },
        generation: 3,
        machine_id: "fresh-machine".into(),
    };
    let mut bootstrap:zuse_protocol::cloud::CloudRuntimeBootstrap=serde_json::from_value(json!({
        "workspaceId":"workspace","zuseAccountId":"account","chatId":"thread","initialSessionId":"session",
        "runtimeCredential":"fresh-credential","runtimeGeneration":3,"gatewayEpoch":4,"runtimeCredentialExpiresAt":9999999999999i64,
        "gatewayUrl":"ws://localhost/gateway","gatewayProtocol":"zuse-rust-rpc-v1","sealedTranscriptKey":"authority-key",
        "providerSandboxId":"fresh-machine","runtimeStorage":{"format":"zuse-rust-engine-v1","storageIncarnationId":"original-storage"}
    })).unwrap();
    assert!(
        crate::Storage::prepare(
            &target.data,
            &database,
            &bootstrap,
            "original-storage",
            "new-enrollment"
        )
        .is_err()
    );
    assert!(!target.data.join("rust-runtime-storage.json").exists());
    let mut wrong = grant.clone();
    wrong.receipt.archive_sha256 = "0".repeat(64);
    bootstrap.extra.insert(
        "rustRecoveryRestore".into(),
        serde_json::to_value(wrong).unwrap(),
    );
    assert!(
        crate::Storage::prepare(
            &target.data,
            &database,
            &bootstrap,
            "original-storage",
            "new-enrollment"
        )
        .is_err()
    );
    assert!(!target.data.join("rust-runtime-storage.json").exists());
    let mut wrong = grant.clone();
    wrong.generation = 2;
    bootstrap.extra.insert(
        "rustRecoveryRestore".into(),
        serde_json::to_value(wrong).unwrap(),
    );
    assert!(
        crate::Storage::prepare(
            &target.data,
            &database,
            &bootstrap,
            "original-storage",
            "new-enrollment"
        )
        .is_err()
    );
    let mut wrong = grant.clone();
    wrong.machine_id = "other-machine".into();
    bootstrap.extra.insert(
        "rustRecoveryRestore".into(),
        serde_json::to_value(wrong).unwrap(),
    );
    assert!(
        crate::Storage::prepare(
            &target.data,
            &database,
            &bootstrap,
            "original-storage",
            "new-enrollment"
        )
        .is_err()
    );
    bootstrap.extra.insert(
        "rustRecoveryRestore".into(),
        serde_json::to_value(grant).unwrap(),
    );
    let mut storage = crate::Storage::prepare(
        &target.data,
        &database,
        &bootstrap,
        "original-storage",
        "new-enrollment",
    )
    .unwrap();
    assert!(storage.initialized());
    storage.commit().unwrap();
    assert_eq!(session(&target.data).read_entries().unwrap().len(), 350);
    assert_eq!(
        crate::Storage::enrollment(&target.data).unwrap().as_deref(),
        Some("new-enrollment")
    );
    assert!(
        crate::Storage::prepare(
            &target.data,
            &database,
            &bootstrap,
            "original-storage",
            "different-enrollment"
        )
        .is_err()
    );
}

/// One scripted outcome per request: a fault, or pass through to memory.
enum Fault {
    Status(u16),
    Dropped,
    Pass,
}
#[derive(Default)]
struct Flaky {
    inner: Memory,
    script: Mutex<std::collections::VecDeque<Fault>>,
    calls: AtomicUsize,
}
impl Flaky {
    fn with(script: impl IntoIterator<Item = Fault>) -> Self {
        Self {
            script: Mutex::new(script.into_iter().collect()),
            ..Default::default()
        }
    }
}
#[async_trait]
impl Objects for Flaky {
    async fn get(&self, name: &str) -> Result<Vec<u8>> {
        self.inner.get(name).await
    }
    async fn put(&self, name: &str, bytes: &[u8]) -> Result<()> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let next = self.script.lock().unwrap().pop_front();
        match next.unwrap_or(Fault::Pass) {
            Fault::Status(status) => Err(TransportError::status(
                status,
                br#"{"error":"database_pool_exhausted"}"#,
            )
            .into()),
            Fault::Dropped => Err(TransportError::failed("connection reset by peer").into()),
            Fault::Pass => self.inner.put(name, bytes).await,
        }
    }
}
fn fast() -> RetryPolicy {
    RetryPolicy {
        attempts: 6,
        base: Duration::from_millis(1),
        cap: Duration::from_millis(4),
    }
}

#[test]
fn only_transient_transport_failures_are_retried() {
    let failed = TransportError::failed("timed out");
    assert!(failed.retryable());
    assert_eq!(failed.code(), "recovery_transport_failed");
    for status in [408, 429, 500, 502, 503, 504, 599] {
        assert!(TransportError::status(status, b"").retryable(), "{status}");
    }
    for status in [400, 401, 403, 404, 409, 412, 413] {
        assert!(!TransportError::status(status, b"").retryable(), "{status}");
    }
    assert_eq!(
        TransportError::status(401, b"").code(),
        "recovery_capability_rejected"
    );
    assert_eq!(
        TransportError::status(503, b"").code(),
        "recovery_transport_rejected:503"
    );
    // Errors that are not transport failures (a corrupt local chunk, a full
    // disk) are never retried.
    assert!(!transport::retryable(&anyhow::anyhow!(
        "recovery_local_chunk_changed"
    )));
    assert!(transport::retryable(
        &anyhow::Error::from(TransportError::status(503, b"")).context("uploading chunk 1/2")
    ));
    // Only a short code from the server's JSON body is kept.
    let error = TransportError::status(409, br#"{"error":"workspace_archive_manifest_conflict"}"#);
    assert_eq!(
        error.to_string(),
        "recovery_transport_rejected:409 (workspace_archive_manifest_conflict)"
    );
    assert_eq!(
        TransportError::status(500, br#"{"error":"Has Spaces and <html>"}"#).server_code,
        None
    );
    assert_eq!(TransportError::status(502, b"<html>").server_code, None);
}

#[test]
fn backoff_doubles_from_one_second_with_jitter_up_to_thirty() {
    let policy = RetryPolicy::default();
    assert_eq!(policy.attempts, 6);
    assert_eq!(policy.delay(0, 0.0), Duration::from_millis(500));
    assert!(policy.delay(0, 0.999) < Duration::from_secs(1));
    assert_eq!(policy.delay(1, 0.0), Duration::from_secs(1));
    assert_eq!(policy.delay(3, 0.0), Duration::from_secs(4));
    for retry in 0..40 {
        for jitter in [0.0, 0.5, 0.999, 7.0, -1.0] {
            let delay = policy.delay(retry, jitter);
            assert!(delay <= Duration::from_secs(30), "{retry} {jitter}");
            assert!(delay >= Duration::from_millis(500), "{retry} {jitter}");
        }
    }
    assert!(policy.delay(30, 0.0) >= Duration::from_secs(15));
}

#[tokio::test]
async fn transient_upload_failures_are_retried_until_the_backup_completes() {
    let temp = tempfile::tempdir().unwrap();
    let layout = layout(temp.path());
    let _db = seed(&layout);
    let helper = Recovery::acquire(binding(), layout, key()).unwrap();
    let objects = Flaky::with([
        Fault::Dropped,
        Fault::Status(503),
        Fault::Status(429),
        Fault::Pass,
        Fault::Status(408),
        Fault::Status(502),
    ]);
    let retrying = Retrying {
        inner: &objects,
        policy: fast(),
    };
    let manifest = helper.backup(&retrying).await.unwrap();
    let stored = objects.inner.bytes.lock().unwrap();
    assert!(stored.contains_key("manifest"));
    assert!(manifest.chunks.iter().all(|c| stored.contains_key(c)));
    assert_eq!(
        objects.calls.load(Ordering::SeqCst),
        manifest.chunks.len() + 1 + 5,
        "each fault costs exactly one extra request"
    );
}

#[tokio::test]
async fn rejected_uploads_fail_at_once_and_exhausted_retries_keep_their_code() {
    for (script, calls, code) in [
        (vec![Fault::Status(401)], 1, "recovery_capability_rejected"),
        (
            vec![Fault::Status(409)],
            1,
            "recovery_transport_rejected:409",
        ),
        (
            vec![Fault::Status(400)],
            1,
            "recovery_transport_rejected:400",
        ),
        (
            (0..6).map(|_| Fault::Status(503)).collect(),
            6,
            "recovery_transport_rejected:503",
        ),
        (
            (0..6).map(|_| Fault::Dropped).collect(),
            6,
            "recovery_transport_failed",
        ),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let layout = layout(temp.path());
        let _db = seed(&layout);
        let helper = Recovery::acquire(binding(), layout, key()).unwrap();
        let objects = Flaky::with(script);
        let retrying = Retrying {
            inner: &objects,
            policy: fast(),
        };
        let error = helper.backup(&retrying).await.unwrap_err();
        assert_eq!(objects.calls.load(Ordering::SeqCst), calls, "{code}");
        assert_eq!(failure_code(&error).as_deref(), Some(code));
        let message = format!("{error:#}");
        assert!(message.contains("uploading chunk 1/"), "{message}");
        assert!(!objects.inner.bytes.lock().unwrap().contains_key("manifest"));
    }
}

#[test]
fn failure_codes_name_the_cause() {
    let code = |error: anyhow::Error| failure_code(&error);
    assert_eq!(
        code(anyhow::anyhow!("recovery_source_changed")).as_deref(),
        Some("recovery_source_changed")
    );
    assert_eq!(
        code(anyhow::anyhow!("recovery_source_changed").context("capturing")).as_deref(),
        Some("recovery_source_changed")
    );
    assert_eq!(
        code(anyhow::Error::from(std::io::Error::from(
            std::io::ErrorKind::StorageFull
        )))
        .as_deref(),
        Some("recovery_scratch_full")
    );
    assert_eq!(
        code(
            anyhow::Error::from(std::io::Error::from(std::io::ErrorKind::NotFound))
                .context("reading chunk")
        )
        .as_deref(),
        Some("recovery_io_notfound")
    );
    assert_eq!(
        code(
            anyhow::anyhow!("another zuse engine is already running")
                .context("recovery_engine_lock_unavailable")
        )
        .as_deref(),
        Some("recovery_engine_lock_unavailable")
    );
    assert_eq!(
        code(
            anyhow::Error::from(TransportError::status(503, b""))
                .context("PUT chunk abc failed after 6 attempt(s)")
                .context("uploading chunk 2/9")
        )
        .as_deref(),
        Some("recovery_transport_rejected:503")
    );
    // No code: the launcher falls back to `archive-upload-failed`.
    assert_eq!(code(anyhow::anyhow!("Something unexpected happened")), None);
}

#[test]
fn printed_errors_never_contain_tokens_keys_or_signed_urls() {
    let token = "4f9a1c0e7b2d8e6f3a5c9b1d0e2f4a6c8b0d2e4f6a8c0b2d4e6f8a0c2b4d6e8f";
    let key = URL_SAFE_NO_PAD.encode([7u8; 32]);
    let config = json!({"token": token, "key": key, "url": "https://api.example.invalid/v1/cloud/workspaces/ws/archive/op"}).to_string();
    let error = anyhow::anyhow!(
        "sent Authorization: Bearer {token} to https://user:hunter2@store.example.invalid/bucket/object?X-Amz-Signature=abcdef0123&X-Amz-Credential=AKIAEXAMPLE key={key} api_token=sk-short123 {}",
        "QWxhZGRpbjpvcGVuIHNlc2FtZQ9876543210abcdefXYZ"
    )
    .context("recovery_archive_credentials_forbidden")
    .context("uploading chunk 1/3 for operation 123e4567-e89b-12d3-a456-426614174000");
    let failure = Failure::describe(&error, &config);
    for secret in [
        token,
        key.as_str(),
        "hunter2",
        "abcdef0123",
        "AKIAEXAMPLE",
        "sk-short123",
        "QWxhZGRpbjpvcGVuIHNlc2FtZQ9876543210abcdefXYZ",
    ] {
        assert!(
            !failure.message.contains(secret),
            "{secret} leaked: {}",
            failure.message
        );
    }
    // Codes, hosts, paths and identifiers stay readable.
    for kept in [
        "recovery_archive_credentials_forbidden",
        "store.example.invalid/bucket/object",
        "123e4567-e89b-12d3-a456-426614174000",
        "uploading chunk 1/3",
    ] {
        assert!(
            failure.message.contains(kept),
            "{kept}: {}",
            failure.message
        );
    }
    assert_eq!(
        failure.code.as_deref(),
        Some("recovery_archive_credentials_forbidden")
    );
    // A secret shorter than the long-run rule is still removed when known.
    let short = Failure::describe(
        &anyhow::anyhow!("rejected deadbeef1"),
        &json!({"token":"deadbeef1"}).to_string(),
    );
    assert_eq!(short.message, "rejected [redacted]");
    // The code file holds just the code.
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("failure-code.next");
    failure.write_code(&path).unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "recovery_archive_credentials_forbidden\n"
    );
}

fn chunk_files(work: &Path) -> usize {
    std::fs::read_dir(work)
        .unwrap()
        .filter(|e| e.as_ref().unwrap().file_name().len() == 64)
        .count()
}

#[tokio::test]
async fn an_unchanged_earlier_archive_is_reused_and_a_changed_source_is_captured_again() {
    let temp = tempfile::tempdir().unwrap();
    let layout = layout(temp.path());
    let _db = seed(&layout);
    let helper = Recovery::acquire(binding(), layout.clone(), key()).unwrap();
    assert!(matches!(helper.prior_archive().unwrap(), Prior::None));
    let objects = Memory::default();
    objects.fail_after.store(1, Ordering::SeqCst);
    assert!(helper.backup(&objects).await.is_err());
    let first: ArchiveManifest =
        serde_json::from_slice(&std::fs::read(layout.work.join("manifest.json")).unwrap()).unwrap();
    assert!(
        !layout.work.join("capture.tar.gz").exists()
            && !layout.work.join("capture-verification").exists(),
        "only the chunks stay on the scratch disk"
    );
    // Supervisor records and locks are not archived; they never invalidate it.
    put(
        &layout.data.join("cloud-runtime-supervisor-recovery.json"),
        b"{}",
    );
    match helper.prior_archive().unwrap() {
        Prior::Reuse(m) => assert_eq!(m.chunks, first.chunks),
        other => panic!("expected reuse, got {other:?}"),
    }
    // Newer work written after the first capture (a wake between attempts).
    put(
        &layout.repositories.join("project/after-wake.txt"),
        b"written after the first capture",
    );
    assert!(matches!(
        helper.prior_archive().unwrap(),
        Prior::Discard("recovery_source_changed")
    ));
    objects.fail_after.store(0, Ordering::SeqCst);
    let second = helper.backup(&objects).await.unwrap();
    assert_ne!(second.chunks, first.chunks, "captured again");
    assert_eq!(
        chunk_files(&layout.work),
        second.chunks.len(),
        "the discarded archive's chunks are gone"
    );
    assert_eq!(
        objects.order.lock().unwrap().last().map(String::as_str),
        Some("manifest")
    );
    // Once published, the archive is never replaced, even if the source moves.
    put(&layout.repositories.join("project/later.txt"), b"later");
    match helper.prior_archive().unwrap() {
        Prior::Reuse(m) => assert_eq!(m.chunks, second.chunks),
        other => panic!("expected reuse, got {other:?}"),
    }
    helper.backup(&objects).await.unwrap();
}

#[tokio::test]
async fn a_damaged_or_unrecorded_earlier_archive_is_handled_without_failing() {
    let temp = tempfile::tempdir().unwrap();
    let layout = layout(temp.path());
    let _db = seed(&layout);
    let helper = Recovery::acquire(binding(), layout.clone(), key()).unwrap();
    let objects = Memory::default();
    objects.fail_after.store(1, Ordering::SeqCst);
    assert!(helper.backup(&objects).await.is_err());
    // Archives from runtimes without a source record are reused as before.
    std::fs::remove_file(layout.work.join("source.sha256")).unwrap();
    put(&layout.repositories.join("project/newer.txt"), b"newer");
    assert!(matches!(helper.prior_archive().unwrap(), Prior::Reuse(_)));
    // A damaged chunk means capturing again, not failing every relaunch.
    let manifest: ArchiveManifest =
        serde_json::from_slice(&std::fs::read(layout.work.join("manifest.json")).unwrap()).unwrap();
    let last = layout.work.join(manifest.chunks.last().unwrap());
    std::fs::write(&last, b"truncated").unwrap();
    assert!(matches!(
        helper.prior_archive().unwrap(),
        Prior::Discard("recovery_local_chunk_changed")
    ));
    // So does an unreadable manifest.
    std::fs::write(layout.work.join("manifest.json"), b"{").unwrap();
    assert!(matches!(
        helper.prior_archive().unwrap(),
        Prior::Discard("recovery_local_manifest_invalid")
    ));
    objects.fail_after.store(0, Ordering::SeqCst);
    let fresh = helper.backup(&objects).await.unwrap();
    assert_eq!(chunk_files(&layout.work), fresh.chunks.len());
    assert!(layout.work.join("source.sha256").exists());
}

/// A chat's backup holds the conversation and its changes, not the repository.
#[tokio::test]
async fn a_backup_of_changes_only_restores_the_checkout_from_github() {
    use crate::saved_checkout::{
        directory, pending, put_back,
        tests::{Computer, fetch},
    };
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().join("machine");
    let layout = layout(&base);
    let db = seed(&layout);
    let old = Computer::new(
        temp.path(),
        layout.data.clone(),
        layout.repositories.clone(),
    );
    old.work();
    std::fs::remove_file(old.checkout.join("large.dat")).unwrap();
    let before = old.state();
    let helper = Recovery::acquire(binding(), layout.clone(), key())
        .unwrap()
        .changes_only(true);
    let objects = Memory::default();
    helper.backup(&objects).await.unwrap();
    assert!(!layout.work.join("saved-checkout").exists());
    assert_eq!(old.state(), before);

    let names = |work: &Path| -> Vec<String> {
        let archive = File::open(work.join("remote-verification.tar.gz")).unwrap();
        tar::Archive::new(flate2::read::GzDecoder::new(archive))
            .entries()
            .unwrap()
            .map(|e| e.unwrap().path().unwrap().to_string_lossy().into_owned())
            .collect()
    };
    let server = super::tests::layout(&temp.path().join("server"));
    let verifier = Recovery::acquire(binding(), server.clone(), key()).unwrap();
    verifier.verify(&objects).await.unwrap();
    let held = names(&server.work);
    for name in ["repositories/changed.txt", "repositories/.env"] {
        assert!(held.iter().any(|held| held == name), "{name}");
    }
    assert!(held.iter().any(|held| held == "saved-checkout/version"));
    assert!(!held.iter().any(|held| held.contains("same.txt")
        || held.contains("node_modules")
        || held.starts_with("repositories/.git/")));

    drop((helper, db));
    std::fs::rename(&base, temp.path().join("retired-machine")).unwrap();
    let target = super::tests::layout(&base);
    let restored = Recovery::acquire(binding(), target.clone(), key()).unwrap();
    restored.restore(&objects).await.unwrap();
    assert!(pending(&target.home));

    // Archived again before GitHub answered: the new backup says the same.
    drop(restored);
    let again = Binding {
        operation_id: "operation-2".into(),
        ..binding()
    };
    let second = Layout {
        work: target.home.join(".zuse-recovery/operation-2"),
        ..target.clone()
    };
    let objects = Memory::default();
    Recovery::acquire(again.clone(), second, key())
        .unwrap()
        .changes_only(true)
        .backup(&objects)
        .await
        .unwrap();
    std::fs::rename(&base, temp.path().join("retired-again")).unwrap();
    let target = super::tests::layout(&base);
    let target = Layout {
        work: target.home.join(".zuse-recovery/operation-2"),
        ..target
    };
    let restored = Recovery::acquire(again, target.clone(), key()).unwrap();
    restored.restore(&objects).await.unwrap();
    put_back(&directory(&target.home), &target.repositories, &fetch).unwrap();
    assert!(!pending(&target.home));
    assert!(target.repositories.join(".zuse-archive").is_dir());
    assert_eq!(old.state(), before);
}
