//! Restoring the code to one of a chat's replies, through the RPCs the
//! clients use, on real temporary Git repositories. A scripted agent edits
//! files as its turns; the test edits by hand in between.
use async_trait::async_trait;
use futures::stream::BoxStream;
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use zuse_doc::{MessagePart, MessageRole, MessageStatus};
use zuse_engine::{EngineCore, HarnessRegistry};
use zuse_protocol::code_restore::{CodeRestorePreview, RestoreChange, RestoredCode};
use zuse_protocol::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SteeringMode,
};
use zuse_providers::{Harness, HarnessError, RunControls};
use zuse_rpc::methods;

type Work = Box<dyn FnOnce(&Path) + Send>;
#[derive(Default)]
struct Script {
    turns: Mutex<VecDeque<Work>>,
    prompts: Mutex<Vec<String>>,
    /// Held turns wait here after their edits.
    hold: Mutex<Option<Arc<tokio::sync::Notify>>>,
}

struct Agent(Arc<Script>);
#[async_trait]
impl Harness for Agent {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Agent"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::TurnBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        _: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        self.0.prompts.lock().unwrap().push(request.prompt.clone());
        let work = self.0.turns.lock().unwrap().pop_front();
        if let Some(work) = work {
            work(Path::new(&request.cwd));
        }
        let hold = self.0.hold.lock().unwrap().take();
        Ok(Box::pin(futures::stream::unfold(
            (0, hold),
            |(step, mut hold)| async move {
                let event = match step {
                    0 => AgentEvent::TextDelta {
                        text: "Done.".into(),
                    },
                    1 => {
                        if let Some(hold) = hold.take() {
                            hold.notified().await;
                        }
                        AgentEvent::Done {
                            status: DoneStatus::Completed,
                            result: None,
                            error: None,
                            session_id: Some("session".into()),
                        }
                    }
                    _ => return None,
                };
                Some((Ok(event), (step + 1, hold)))
            },
        )))
    }
}

fn git(cwd: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "test@test")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "test@test")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn write(root: &Path, path: &str, bytes: impl AsRef<[u8]>) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// Every file and symlink below `root` except `.git`, with its content and
/// whether it can run.
fn disk(root: &Path) -> BTreeMap<String, (Vec<u8>, bool)> {
    fn walk(root: &Path, dir: &Path, into: &mut BTreeMap<String, (Vec<u8>, bool)>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let metadata = std::fs::symlink_metadata(&path).unwrap();
            if name == ".git" {
                continue;
            }
            if metadata.is_dir() {
                walk(root, &path, into);
            } else if metadata.is_symlink() {
                let target = std::fs::read_link(&path).unwrap();
                into.insert(name, (target.into_os_string().into_encoded_bytes(), false));
            } else {
                #[cfg(unix)]
                let runs = {
                    use std::os::unix::fs::PermissionsExt;
                    metadata.permissions().mode() & 0o100 != 0
                };
                #[cfg(not(unix))]
                let runs = false;
                into.insert(name, (std::fs::read(&path).unwrap(), runs));
            }
        }
    }
    let mut files = BTreeMap::new();
    walk(root, root, &mut files);
    files
}

struct World {
    core: EngineCore,
    client: zuse_rpc::RpcClient,
    script: Arc<Script>,
    root: PathBuf,
    dir: tempfile::TempDir,
}

impl World {
    /// A repository with a committed `src/app.txt`, `old.txt` and ignore
    /// rules, and one chat working in it.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-b", "main"]);
        write(&root, "src/app.txt", "one\n");
        write(&root, "old.txt", "old\n");
        write(&root, ".gitignore", "build/\n.env\n");
        git(&root, &["add", "."]);
        git(&root, &["commit", "-m", "initial"]);
        let root = std::fs::canonicalize(root).unwrap();
        let (core, client, script) = Self::boot(dir.path());
        core.workspace
            .create_chat(
                "chat",
                None,
                Some(&core.device_id),
                None,
                Some(root.to_string_lossy().into_owned()),
            )
            .unwrap();
        Self {
            core,
            client,
            script,
            root,
            dir,
        }
    }

    fn boot(dir: &Path) -> (EngineCore, zuse_rpc::RpcClient, Arc<Script>) {
        let script = Arc::new(Script::default());
        let registry = HarnessRegistry::new();
        registry.register(Arc::new(Agent(script.clone())));
        let core =
            EngineCore::assemble(&dir.join("data"), Arc::new(registry), HarnessId::Mock, None)
                .unwrap();
        let client = zuse_rpc::memory_client(core.rpc_service());
        (core, client, script)
    }

    async fn restart(self) -> Self {
        let Self {
            core,
            client,
            root,
            dir,
            ..
        } = self;
        core.shutdown().await;
        drop(client);
        drop(core);
        let (core, client, script) = Self::boot(dir.path());
        Self {
            core,
            client,
            script,
            root,
            dir,
        }
    }

    async fn send(&self, chat: &str, work: impl FnOnce(&Path) + Send + 'static) {
        self.ask(chat, "Go on", work).await;
    }

    async fn ask(&self, chat: &str, prompt: &str, work: impl FnOnce(&Path) + Send + 'static) {
        self.script.turns.lock().unwrap().push_back(Box::new(work));
        let request = RunRequest {
            plan: false,
            mcp: None,
            prompt: prompt.into(),
            harness: Some(HarnessId::Mock),
            model: None,
            reasoning: None,
            model_options: Default::default(),
            cwd: self.root.to_string_lossy().into_owned(),
            sandbox: SandboxLevel::WorkspaceWrite,
            auto_approve: true,
            resume: None,
            attachments: vec![],
            worktree: None,
        };
        self.core
            .sessions
            .dispatch(chat, HarnessId::Mock, request, None)
            .await
            .unwrap();
    }

    fn replies(&self, chat: &str) -> Vec<String> {
        let entries = self.core.doc_host.open(chat).unwrap().doc().read_entries();
        entries
            .unwrap()
            .into_iter()
            .filter(|entry| {
                entry.role == MessageRole::Assistant
                    && entry.status == Some(MessageStatus::Complete)
            })
            .map(|entry| entry.id)
            .collect()
    }

    /// Run one agent turn that does `work`; its reply's id.
    async fn turn(&self, work: impl FnOnce(&Path) + Send + 'static) -> String {
        let before = self.replies("chat").len();
        self.send("chat", work).await;
        for _ in 0..1_000 {
            let replies = self.replies("chat");
            if replies.len() > before && self.refusal(&replies[before]).await.is_none() {
                return replies[before].clone();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let last = self.replies("chat").pop().unwrap_or_default();
        panic!("the turn was not saved: {:?}", self.refusal(&last).await);
    }

    fn at(&self, message: &str) -> serde_json::Value {
        serde_json::json!({ "chatId": "chat", "messageId": message })
    }

    /// Why the code cannot go back to `message` right now.
    async fn refusal(&self, message: &str) -> Option<String> {
        self.client
            .call(methods::PREVIEW_CODE_RESTORE, self.at(message))
            .await
            .err()
            .map(|error| error.to_string())
    }

    /// The restore rows in the transcript: (id, undone, can be undone).
    fn rows(&self) -> Vec<(String, bool, bool)> {
        let entries = self
            .core
            .doc_host
            .open("chat")
            .unwrap()
            .doc()
            .read_entries();
        let parts = entries.unwrap().into_iter().flat_map(|entry| entry.parts);
        parts
            .filter_map(|part| match part {
                MessagePart::CodeRestored {
                    id,
                    undone,
                    can_undo,
                    ..
                } => Some((id, undone, can_undo)),
                _ => None,
            })
            .collect()
    }

    async fn preview(&self, message: &str) -> CodeRestorePreview {
        self.client
            .call_as(methods::PREVIEW_CODE_RESTORE, self.at(message))
            .await
            .unwrap()
    }

    async fn apply(&self, message: &str, expected: &str) -> Result<RestoredCode, String> {
        let mut params = self.at(message);
        params["expected"] = expected.into();
        self.client
            .call_as(methods::RESTORE_CODE, params)
            .await
            .map_err(|error| error.to_string())
    }

    /// Preview, then restore what the preview listed.
    async fn restore(&self, message: &str) -> (CodeRestorePreview, RestoredCode) {
        let preview = self.preview(message).await;
        let restored = self.apply(message, &preview.expected).await.unwrap();
        (preview, restored)
    }

    async fn dispose(self) {
        self.core.shutdown().await;
    }
}

fn changes(preview: &CodeRestorePreview) -> BTreeMap<&str, RestoreChange> {
    preview
        .files
        .iter()
        .map(|file| (file.path.as_str(), file.change))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_folder_goes_back_to_the_reply_and_undo_returns_every_byte() {
    use RestoreChange::*;
    let world = World::new();
    let root = &world.root;
    // Ignored files, and an untracked one from before any turn.
    write(root, ".env", "SECRET=1");
    write(root, "build/out.o", "object");
    write(root, "notes.txt", "mine\n");
    let binary: Vec<u8> = (0..=255u8).cycle().take(5_000).collect();
    let first = {
        let binary = binary.clone();
        world
            .turn(move |cwd| {
                write(cwd, "src/app.txt", "two\n");
                write(cwd, "logo.bin", binary);
                write(cwd, "run.sh", "#!/bin/sh\n");
                write(cwd, "a b/ünï.txt", "spaces\n");
            })
            .await
    };
    let then = disk(root);
    world
        .turn(|cwd| {
            write(cwd, "src/app.txt", "three\n");
            write(cwd, "logo.bin", [0u8, 159, 146, 150]);
            write(cwd, "deep/er/created.txt", "new\n");
            std::fs::remove_file(cwd.join("old.txt")).unwrap();
            std::fs::rename(cwd.join("a b/ünï.txt"), cwd.join("renamed.txt")).unwrap();
            // A folder where a file was.
            std::fs::remove_file(cwd.join("notes.txt")).unwrap();
            write(cwd, "notes.txt/inside.txt", "folder now\n");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let run = std::fs::Permissions::from_mode(0o755);
                std::fs::set_permissions(cwd.join("run.sh"), run).unwrap();
                std::os::unix::fs::symlink("src/app.txt", cwd.join("link")).unwrap();
            }
            write(cwd, "build/out.o", "object 2");
        })
        .await;
    let index = git(root, &["ls-files", "--stage"]);
    let later = disk(root);

    let (preview, restored) = world.restore(&first).await;
    let listed = changes(&preview);
    for (path, change) in [
        ("src/app.txt", Restored),
        ("logo.bin", Restored),
        ("deep/er/created.txt", Removed),
        ("old.txt", BroughtBack),
        ("a b/ünï.txt", BroughtBack),
        ("renamed.txt", Removed),
        ("notes.txt", BroughtBack),
        ("notes.txt/inside.txt", Removed),
    ] {
        assert_eq!(listed.get(path), Some(&change), "{path}: {listed:?}");
    }
    assert!(!listed.keys().any(|path| path.starts_with("build")));
    assert!(preview.confirm && !preview.commits_kept);
    assert!(preview.files.iter().all(|file| !file.outside));

    // Everything as it was then, except the ignored file, which stays.
    let mut expected = then.clone();
    expected.insert("build/out.o".into(), later["build/out.o"].clone());
    assert_eq!(disk(root), expected);
    assert!(!root.join("deep").exists(), "emptied folders go too");
    assert_eq!(git(root, &["ls-files", "--stage"]), index);

    // Nothing changed since: Undo needs no question, and is exact.
    let undo = world.preview(&restored.marker_id).await;
    assert!(!undo.confirm);
    let undone = world
        .apply(&restored.marker_id, &undo.expected)
        .await
        .unwrap();
    assert!(undone.undone && undone.message_id == first);
    assert_eq!(disk(root), later);
    // The restore's own row says so, and has nothing left to offer.
    assert_eq!(undone.marker_id, restored.marker_id);
    assert_eq!(world.rows(), [(restored.marker_id, true, false)]);

    // The reply still offers it.
    world.restore(&first).await;
    assert_eq!(disk(root), expected);
    world.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn edits_made_by_hand_are_named_and_come_back_with_undo() {
    let world = World::new();
    let root = &world.root;
    let first = world.turn(|cwd| write(cwd, "src/app.txt", "two\n")).await;
    world.turn(|cwd| write(cwd, "agent.txt", "agent\n")).await;
    write(root, "src/app.txt", "by hand\n");
    write(root, "mine.txt", "by hand\n");
    // Between two turns, not only after the last.
    let between = "typed between turns\n";
    write(root, "between.txt", between);
    world.turn(|cwd| write(cwd, "agent2.txt", "agent\n")).await;
    let later = disk(root);

    let (preview, restored) = world.restore(&first).await;
    let outside: Vec<_> = preview
        .files
        .iter()
        .filter(|file| file.outside)
        .map(|file| file.path.as_str())
        .collect();
    assert_eq!(outside, ["between.txt", "mine.txt", "src/app.txt"]);
    assert!(!root.join("mine.txt").exists());

    // Work done after the restore: Undo asks, lists it, and keeps a copy.
    write(root, "after.txt", "after\n");
    let undo = world.preview(&restored.marker_id).await;
    assert!(undo.confirm);
    assert_eq!(changes(&undo)["after.txt"], RestoreChange::Removed);
    let undone = world
        .apply(&restored.marker_id, &undo.expected)
        .await
        .unwrap();
    assert_eq!(disk(root), later);
    // Those edits are reachable from a row of their own, the first ones too.
    let (one, two) = (restored.marker_id, undone.marker_id);
    let both = [(one.clone(), false, true), (two.clone(), true, true)];
    assert_eq!(world.rows(), both);
    world.restore(&two).await;
    assert_eq!(std::fs::read(root.join("after.txt")).unwrap(), b"after\n");
    let rows = [(one.clone(), false, true), (two, false, false)];
    assert_eq!(world.rows(), rows);
    world.restore(&one).await;
    assert_eq!(disk(root), later);
    world.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_list_that_is_out_of_date_changes_nothing() {
    let world = World::new();
    let first = world.turn(|cwd| write(cwd, "src/app.txt", "two\n")).await;
    world.turn(|cwd| write(cwd, "src/app.txt", "three\n")).await;
    let preview = world.preview(&first).await;
    write(&world.root, "typed-meanwhile.txt", "x");
    let before = disk(&world.root);
    let error = world.apply(&first, &preview.expected).await.unwrap_err();
    assert!(error.contains("changed while this was open"), "{error}");
    assert_eq!(disk(&world.root), before);
    world.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn commits_and_the_branch_stay_when_the_files_go_back() {
    let world = World::new();
    let root = &world.root;
    let first = world
        .turn(|cwd| write(cwd, "uncommitted.txt", "loose\n"))
        .await;
    let then = disk(root);
    world
        .turn(|cwd| {
            write(cwd, "src/app.txt", "committed\n");
            git(cwd, &["add", "."]);
            git(cwd, &["commit", "-m", "work"]);
            git(cwd, &["switch", "-c", "other"]);
            git(cwd, &["rm", "-q", "old.txt"]);
            git(cwd, &["commit", "-m", "more"]);
        })
        .await;
    let later = disk(root);
    let head = git(root, &["rev-parse", "HEAD"]);
    let (preview, restored) = world.restore(&first).await;
    assert!(preview.commits_kept);
    assert_eq!(preview.branch_then.as_deref(), Some("main"));
    assert_eq!(disk(root), then);
    assert_eq!(git(root, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(root, &["branch", "--show-current"]), "other");
    world.restore(&restored.marker_id).await;
    assert_eq!(disk(root), later);
    assert_eq!(git(root, &["status", "--porcelain"]), "");
    world.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn ignore_rules_that_changed_since_never_cost_a_file() {
    let world = World::new();
    let root = &world.root;
    write(root, ".env", "SECRET=1");
    let first = world
        .turn(|cwd| write(cwd, "cache.db", "saved then\n"))
        .await;
    world
        .turn(|cwd| {
            // `.env` stops being ignored; `cache.db` starts, and is deleted.
            write(cwd, ".gitignore", "build/\ncache.db\n");
            std::fs::remove_file(cwd.join("cache.db")).unwrap();
        })
        .await;
    let later = disk(root);
    let (preview, restored) = world.restore(&first).await;
    assert_eq!(preview.left_alone, [".env"]);
    assert_eq!(
        changes(&preview),
        BTreeMap::from([
            (".gitignore", RestoreChange::Restored),
            ("cache.db", RestoreChange::BroughtBack),
        ])
    );
    assert_eq!(std::fs::read(root.join(".env")).unwrap(), b"SECRET=1");
    assert_eq!(
        std::fs::read(root.join("cache.db")).unwrap(),
        b"saved then\n"
    );
    let undo = world.preview(&restored.marker_id).await;
    assert!(!undo.confirm, "{undo:?}");
    world
        .apply(&restored.marker_id, &undo.expected)
        .await
        .unwrap();
    assert_eq!(disk(root), later);

    // Ignored now, saved then, and edited since: replaced, but not lost.
    write(root, "cache.db", "ignored edit\n");
    let (preview, restored) = world.restore(&first).await;
    assert_eq!(changes(&preview)["cache.db"], RestoreChange::Restored);
    world.restore(&restored.marker_id).await;
    assert_eq!(
        std::fs::read(root.join("cache.db")).unwrap(),
        b"ignored edit\n"
    );
    world.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_with_ignored_files_in_the_way_is_never_replaced() {
    let world = World::new();
    let root = &world.root;
    let first = world.turn(|cwd| write(cwd, "spot", "a file\n")).await;
    world
        .turn(|cwd| {
            std::fs::remove_file(cwd.join("spot")).unwrap();
            write(cwd, "spot/build/kept.o", "not saved anywhere");
        })
        .await;
    let before = disk(root);
    let error = world
        .client
        .call(methods::PREVIEW_CODE_RESTORE, world.at(&first))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("“spot” is in the way"), "{error}");
    assert_eq!(disk(root), before);
    world.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn nested_repositories_and_large_untracked_files_are_left_alone() {
    let world = World::new();
    let root = &world.root;
    let first = world.turn(|cwd| write(cwd, "src/app.txt", "two\n")).await;
    world
        .turn(|cwd| {
            write(cwd, "src/app.txt", "three\n");
            write(cwd, "nested/file.txt", "theirs\n");
            git(&cwd.join("nested"), &["init"]);
            git(&cwd.join("nested"), &["add", "."]);
            git(&cwd.join("nested"), &["commit", "-m", "nested"]);
            write(cwd, "large.dat", vec![7u8; 9 * 1024 * 1024]);
        })
        .await;
    let (preview, _) = world.restore(&first).await;
    assert_eq!(
        changes(&preview),
        BTreeMap::from([("src/app.txt", RestoreChange::Restored)])
    );
    assert!(preview.left_alone.contains(&"large.dat".to_owned()));
    assert!(root.join("large.dat").exists());
    assert!(root.join("nested/file.txt").exists());
    world.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restore_waits_for_no_one_and_says_why_it_is_unavailable() {
    let world = World::new();
    let first = world.turn(|cwd| write(cwd, "src/app.txt", "two\n")).await;

    let unknown = world.refusal("no-such-message").await.unwrap();
    assert!(unknown.contains("not saved after this message"));

    // A turn running in this chat, then in another chat of the same folder.
    let cwd = Some(world.root.to_string_lossy().into_owned());
    world
        .core
        .workspace
        .create_chat("other", None, Some(&world.core.device_id), None, cwd)
        .unwrap();
    for (chat, expected) in [
        ("chat", "Wait for the agent to finish"),
        ("other", "is working in the same folder"),
    ] {
        let release = Arc::new(tokio::sync::Notify::new());
        *world.script.hold.lock().unwrap() = Some(release.clone());
        world
            .send(chat, |cwd| write(cwd, "src/app.txt", "held\n"))
            .await;
        let running = world.refusal(&first).await.unwrap();
        assert!(running.contains(expected), "{running}");
        let error = world.apply(&first, "anything").await.unwrap_err();
        assert!(error.contains(expected), "{error}");
        release.notify_one();
        for _ in 0..500 {
            if world.refusal(&first).await.is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(world.refusal(&first).await, None);
    }

    // The commit the saved state leans on is gone from the repository.
    git(&world.root, &["checkout", "-q", "--orphan", "fresh"]);
    write(&world.root, "old.txt", "different\n");
    git(&world.root, &["add", "-A"]);
    git(&world.root, &["commit", "-q", "-m", "fresh"]);
    git(&world.root, &["branch", "-D", "main"]);
    git(&world.root, &["reflog", "expire", "--expire=now", "--all"]);
    git(&world.root, &["gc", "-q", "--prune=now"]);
    let pruned = world.refusal(&first).await.unwrap();
    assert!(pruned.contains("no longer in the repository"), "{pruned}");
    world.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn saved_turns_survive_a_restart_and_repository_cleanup() {
    let world = World::new();
    let first = world
        .turn(|cwd| {
            write(cwd, "src/app.txt", "two\n");
            // Staged content lives in the repository only until it is pruned.
            write(cwd, "staged.txt", "staged then\n");
            git(cwd, &["add", "staged.txt"]);
        })
        .await;
    let then = disk(&world.root);
    world
        .turn(|cwd| {
            write(cwd, "src/app.txt", "three\n");
            write(cwd, "staged.txt", "other\n");
            git(cwd, &["add", "staged.txt"]);
        })
        .await;
    git(&world.root, &["gc", "-q", "--prune=now"]);
    let world = world.restart().await;
    assert_eq!(world.refusal(&first).await, None);
    world.restore(&first).await;
    assert_eq!(disk(&world.root), then);
    world.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn only_recent_turns_are_kept_and_the_kept_ones_still_restore() {
    let world = World::new();
    let mut replies = Vec::new();
    for turn in 0..62 {
        let text = format!("turn {turn}\n");
        replies.push(world.turn(move |cwd| write(cwd, "src/app.txt", text)).await);
    }
    let old = world.refusal(&replies[0]).await.unwrap();
    assert!(old.contains("too far back"), "{old}");
    world.restore(&replies[20]).await;
    assert_eq!(
        std::fs::read(world.root.join("src/app.txt")).unwrap(),
        b"turn 20\n"
    );
    world.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_transcript_shows_the_restore_and_the_agent_hears_about_it_once() {
    let world = World::new();
    let first = world.turn(|cwd| write(cwd, "src/app.txt", "two\n")).await;
    world.turn(|cwd| write(cwd, "created.txt", "x\n")).await;
    let (_, restored) = world.restore(&first).await;
    let entries = world
        .core
        .doc_host
        .open("chat")
        .unwrap()
        .doc()
        .read_entries();
    let marker = entries.unwrap().pop().unwrap();
    assert_eq!(marker.role, MessageRole::System);
    assert!(matches!(
        &marker.parts[..],
        [MessagePart::CodeRestored { id, message_id, title, undone: false, can_undo: true }]
            if *id == restored.marker_id && *message_id == first && title == "Go on"
    ));
    world.turn(|_| {}).await;
    world.turn(|_| {}).await;
    let prompts = world.script.prompts.lock().unwrap().clone();
    let told = &prompts[prompts.len() - 2];
    assert!(told.contains("restored the files in this folder"), "{told}");
    assert!(told.contains("- created.txt (deleted)"), "{told}");
    assert!(told.ends_with("Go on"));
    assert!(!prompts.last().unwrap().contains("restored the files"));
    world.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn line_endings_come_back_exactly_whatever_git_would_store() {
    let world = World::new();
    let root = &world.root;
    git(root, &["config", "core.autocrlf", "input"]);
    write(
        root,
        ".gitattributes",
        "*.txt text=auto\n*.lf text eol=crlf\n",
    );
    let first = world
        .turn(|cwd| {
            write(cwd, "windows.txt", "a\r\nb\r\n");
            write(cwd, "mixed.txt", "a\r\nb\nc\r\n");
            write(cwd, "unix.lf", "a\nb\n");
            write(cwd, "same.txt", "kept\r\n");
        })
        .await;
    let then = disk(root);
    world
        .turn(|cwd| {
            write(cwd, "windows.txt", "a\nb\nchanged\n");
            // Only the line endings differ.
            write(cwd, "mixed.txt", "a\nb\nc\n");
            write(cwd, "unix.lf", "a\r\nchanged\r\n");
        })
        .await;
    let later = disk(root);
    let (preview, restored) = world.restore(&first).await;
    let listed: Vec<_> = changes(&preview).into_keys().collect();
    assert_eq!(listed, ["mixed.txt", "unix.lf", "windows.txt"]);
    assert!(preview.files.iter().all(|file| !file.outside));
    assert_eq!(disk(root), then);
    let undo = world.preview(&restored.marker_id).await;
    assert!(!undo.confirm);
    world.restore(&restored.marker_id).await;
    assert_eq!(disk(root), later);
    world.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn tracked_files_that_are_ignored_go_back_too() {
    let world = World::new();
    let root = &world.root;
    write(root, "build/tracked.js", "one\n");
    git(root, &["add", "-f", "build/tracked.js"]);
    git(root, &["commit", "-m", "tracked though ignored"]);
    // Uncommitted changes, so the snapshot starts from an empty index.
    write(root, "loose.txt", "loose\n");
    let first = world.turn(|cwd| write(cwd, "src/app.txt", "two\n")).await;
    world
        .turn(|cwd| {
            write(cwd, "build/tracked.js", "two\n");
            write(cwd, "build/untracked.o", "object");
        })
        .await;
    let (preview, _) = world.restore(&first).await;
    assert_eq!(
        changes(&preview),
        BTreeMap::from([("build/tracked.js", RestoreChange::Restored)])
    );
    assert_eq!(
        std::fs::read(root.join("build/tracked.js")).unwrap(),
        b"one\n"
    );
    assert!(root.join("build/untracked.o").exists());
    world.dispose().await;
}

/// Files in a folder that cannot be written fail the restore.
#[cfg(unix)]
fn allow_writes(folder: &Path, allow: bool) {
    use std::os::unix::fs::PermissionsExt;
    let mode = if allow { 0o755 } else { 0o555 };
    std::fs::set_permissions(folder, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_restore_puts_the_files_back() {
    let world = World::new();
    let root = &world.root;
    let first = world.turn(|cwd| write(cwd, "locked/a.txt", "then\n")).await;
    world
        .turn(|cwd| {
            write(cwd, "locked/a.txt", "now\n");
            write(cwd, "created.txt", "x\n");
        })
        .await;
    write(root, "src/app.txt", "by hand\n");
    let before = disk(root);
    let preview = world.preview(&first).await;
    allow_writes(&root.join("locked"), false);
    let error = world.apply(&first, &preview.expected).await.unwrap_err();
    allow_writes(&root.join("locked"), true);
    assert!(error.contains("nothing was changed"), "{error}");
    assert_eq!(disk(root), before);
    assert!(matches!(&world.rows()[..], [(_, true, false)]));
    world.restore(&first).await;
    world.dispose().await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_restore_that_stops_halfway_can_still_be_undone() {
    let world = World::new();
    let root = &world.root;
    let first = world
        .turn(|cwd| {
            write(cwd, "locked/a.txt", "then\n");
            write(cwd, "open/keep.txt", "keep\n");
        })
        .await;
    world
        .turn(|cwd| {
            write(cwd, "locked/a.txt", "now\n");
            write(cwd, "open/created.txt", "x\n");
        })
        .await;
    write(root, "open/created.txt", "edited by hand\n");
    let before = disk(root);
    let preview = world.preview(&first).await;

    // Writing `locked` fails, and by the time the files are put back the
    // removed one cannot be created again either.
    allow_writes(&root.join("locked"), false);
    let open = root.join("open");
    let watcher = std::thread::spawn(move || {
        for _ in 0..20_000 {
            if !open.join("created.txt").exists() {
                allow_writes(&open, false);
                return;
            }
            std::thread::sleep(Duration::from_micros(500));
        }
        panic!("the restore never started");
    });
    let error = world.apply(&first, &preview.expected).await.unwrap_err();
    watcher.join().unwrap();
    allow_writes(&root.join("locked"), true);
    allow_writes(&root.join("open"), true);
    assert!(error.contains("Undo in the chat"), "{error}");
    assert_ne!(disk(root), before);

    // The row was written before the files were, also across a restart.
    let world = world.restart().await;
    let rows = world.rows();
    let [(row, false, true)] = &rows[..] else {
        panic!("{rows:?}");
    };
    world.restore(row).await;
    assert_eq!(disk(&world.root), before);
    world.dispose().await;
}

/// Same size in Git and on disk, but not the same bytes.
#[tokio::test(flavor = "multi_thread")]
async fn files_git_stores_in_another_encoding_come_back_exactly() {
    fn utf16(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }
    let world = World::new();
    let root = &world.root;
    write(
        root,
        ".gitattributes",
        "*.u16 text working-tree-encoding=UTF-16LE\n",
    );
    assert_eq!(utf16("a中").len(), "a中".len());
    let first = world
        .turn(|cwd| {
            write(cwd, "same.u16", utf16("a中"));
            write(cwd, "longer.u16", utf16("abc\n"));
        })
        .await;
    let then = disk(root);
    world
        .turn(|cwd| {
            write(cwd, "same.u16", utf16("b国"));
            write(cwd, "longer.u16", utf16("abcd\n"));
        })
        .await;
    let later = disk(root);
    let (_, restored) = world.restore(&first).await;
    assert_eq!(disk(root), then);
    world.restore(&restored.marker_id).await;
    assert_eq!(disk(root), later);
    world.dispose().await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn names_with_line_breaks_and_quotes_go_back_too() {
    let world = World::new();
    let root = &world.root;
    let names = ["end\r", "a\rb", "new\nline", "\"quoted\\", "both\r\n"];
    let first = world
        .turn(move |cwd| names.iter().for_each(|name| write(cwd, name, "then\r\n")))
        .await;
    let then = disk(root);
    world
        .turn(move |cwd| names.iter().for_each(|name| write(cwd, name, "now\n")))
        .await;
    let later = disk(root);
    let (preview, restored) = world.restore(&first).await;
    assert_eq!(preview.files.len(), names.len());
    assert_eq!(disk(root), then);
    world.restore(&restored.marker_id).await;
    assert_eq!(disk(root), later);
    world.dispose().await;
}

/// More than fits in the pipes to and from git at once.
#[tokio::test(flavor = "multi_thread")]
async fn thousands_of_files_go_back() {
    fn fill(cwd: &Path, text: &str) {
        for file in 0..4_000 {
            write(cwd, &format!("many/{file}-{}.txt", "x".repeat(100)), text);
        }
    }
    let world = World::new();
    let first = world.turn(|cwd| fill(cwd, "then\n")).await;
    world.turn(|cwd| fill(cwd, "now\n")).await;
    let restore = tokio::time::timeout(Duration::from_secs(120), world.restore(&first));
    let (preview, _) = restore.await.expect("the restore hangs");
    assert_eq!(preview.files.len(), 4_000);
    let files = disk(&world.root);
    let mut many = files.iter().filter(|(path, _)| path.starts_with("many/"));
    assert!(many.all(|(_, (bytes, _))| bytes == b"then\n"));
    world.dispose().await;
}

/// It was there at the reply, unsaved, so its absence from what was saved
/// must not delete it. Being tracked by now changes nothing about that.
#[tokio::test(flavor = "multi_thread")]
async fn an_ignored_file_that_was_added_to_git_since_is_kept() {
    let world = World::new();
    let root = &world.root;
    write(root, ".env", "SECRET=1");
    let first = world.turn(|cwd| write(cwd, "src/app.txt", "two\n")).await;
    world
        .turn(|cwd| {
            write(cwd, "src/app.txt", "three\n");
            write(cwd, "created.txt", "x\n");
            git(cwd, &["add", "-f", ".env"]);
        })
        .await;
    let (preview, _) = world.restore(&first).await;
    assert_eq!(preview.left_alone, [".env"]);
    assert_eq!(
        changes(&preview),
        BTreeMap::from([
            ("src/app.txt", RestoreChange::Restored),
            ("created.txt", RestoreChange::Removed),
        ])
    );
    assert_eq!(std::fs::read(root.join(".env")).unwrap(), b"SECRET=1");
    world.dispose().await;
}

/// Route `*.slow` through `script`, which passes the content on.
#[cfg(unix)]
fn slow_filter(root: &Path, direction: &str, script: String) {
    write(root, ".gitattributes", "*.slow filter=slow\n");
    git(root, &["config", "filter.slow.clean", "cat"]);
    git(root, &["config", "filter.slow.smudge", "cat"]);
    git(
        root,
        &["config", &format!("filter.slow.{direction}"), &script],
    );
}

#[cfg(unix)]
async fn appears(path: &Path) {
    for _ in 0..1_000 {
        if path.exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("{path:?} never appeared");
}

/// The branch pickers name a folder, not a chat.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn the_branch_cannot_be_switched_while_files_are_written() {
    let world = World::new();
    let root = &world.root;
    git(root, &["branch", "other"]);
    let (started, seen) = (
        world.dir.path().join("started"),
        world.dir.path().join("seen"),
    );
    let (head, touch, copy) = (root.join(".git/HEAD"), started.display(), seen.display());
    slow_filter(
        root,
        "smudge",
        format!(
            "touch {touch}; sleep 2; cat {} > {copy}; cat",
            head.display()
        ),
    );
    let first = world.turn(|cwd| write(cwd, "a.slow", "then\n")).await;
    world.turn(|cwd| write(cwd, "a.slow", "now\n")).await;
    let preview = world.preview(&first).await;
    let switch = async {
        appears(&started).await;
        let params = serde_json::json!({ "repoPath": root, "refName": "other" });
        world
            .client
            .call(methods::SWITCH_REF, params)
            .await
            .unwrap();
    };
    let (restored, ()) = tokio::join!(world.apply(&first, &preview.expected), switch);
    restored.unwrap();
    let during = std::fs::read_to_string(&seen).unwrap();
    assert_eq!(during.trim(), "ref: refs/heads/main");
    assert_eq!(git(root, &["branch", "--show-current"]), "other");
    assert_eq!(std::fs::read(root.join("a.slow")).unwrap(), b"then\n");
    world.dispose().await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_deleted_while_its_turn_is_being_saved_leaves_nothing() {
    let world = World::new();
    let started = world.dir.path().join("started");
    let (touch, script) = (started.clone(), world.root.clone());
    world
        .send("chat", move |cwd| {
            write(cwd, "a.slow", "x\n");
            slow_filter(
                &script,
                "clean",
                format!("touch {}; sleep 1; cat", touch.display()),
            );
        })
        .await;
    appears(&started).await;
    let delete = serde_json::json!({ "op": "deleteChat", "chatId": "chat" });
    world.client.call(methods::MUTATE, delete).await.unwrap();
    tokio::time::sleep(Duration::from_secs(4)).await;
    let histories = world.dir.path().join("data/turn-snapshots/history");
    let left = std::fs::read_dir(histories).map_or(0, |entries| entries.count());
    assert_eq!(left, 0);
    world.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn edits_after_a_prompt_that_was_never_delivered_are_named() {
    let world = World::new();
    let root = &world.root;
    let first = world.turn(|cwd| write(cwd, "src/app.txt", "two\n")).await;
    let cwd = root.to_string_lossy();
    world
        .core
        .diff_sync
        .note_turn_start("chat", &cwd, true)
        .await;
    write(root, "old.txt", "by hand\n");
    world.turn(|cwd| write(cwd, "src/app.txt", "three\n")).await;
    let preview = world.preview(&first).await;
    let outside: Vec<_> = preview.files.iter().filter(|file| file.outside).collect();
    assert_eq!(outside.len(), 1, "{preview:?}");
    assert_eq!(outside[0].path, "old.txt");
    world.dispose().await;
}
