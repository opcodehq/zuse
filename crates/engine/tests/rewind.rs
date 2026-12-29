//! Going back to a message you sent: the chat, its files and its agent return
//! to before it, and Undo brings all three back.
use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use zuse_engine::{EngineCore, HarnessRegistry};
use zuse_protocol::rewind::{
    FilesReason, PREVIEW_REWIND, REWIND_CHAT, RewindFiles, RewindOutcome, RewindPreview,
    UNDO_REWIND,
};
use zuse_protocol::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SteeringMode,
};
use zuse_providers::{Harness, HarnessError, RunControls, SessionCut};

/// An agent that does what its prompt says: `write <file> <text>`,
/// `delete <file>`, `commit`, or `wait` until it is stopped.
struct Writer {
    requests: Arc<Mutex<Vec<RunRequest>>>,
    copies_sessions: bool,
}

#[async_trait]
impl Harness for Writer {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Writer"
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
    async fn fork_session_before(&self, cut: &SessionCut) -> Result<Option<String>, HarnessError> {
        Ok(self
            .copies_sessions
            .then(|| format!("{} before {}", cut.session_id, cut.prompt)))
    }
    async fn run(
        &self,
        request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let cwd = PathBuf::from(&request.cwd);
        let order = request.prompt.lines().last().unwrap_or_default().to_owned();
        let session = request
            .resume
            .clone()
            .unwrap_or_else(|| format!("session {}", self.requests.lock().unwrap().len()));
        self.requests.lock().unwrap().push(request.clone());
        let mut words = order.splitn(3, ' ');
        match (words.next(), words.next(), words.next()) {
            (Some("write"), Some(file), Some(text)) => {
                let file = cwd.join(file);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, text).unwrap();
            }
            (Some("delete"), Some(file), _) => std::fs::remove_file(cwd.join(file)).unwrap(),
            (Some("commit"), ..) => {
                git(&cwd, &["add", "-A"]);
                git(&cwd, &["commit", "-qm", "agent"]);
            }
            _ => {}
        }
        let unread = order == "stop before reading";
        let started = AgentEvent::SessionStarted {
            harness: HarnessId::Mock,
            model: "writer".into(),
            tools: Vec::new(),
            cwd: request.cwd.clone(),
            session_id: session.clone(),
            assistant_message_id: String::new(),
        };
        let done = |status| AgentEvent::Done {
            status,
            result: None,
            error: None,
            session_id: Some(session),
        };
        if unread {
            let end = done(DoneStatus::Interrupted);
            return Ok(futures::stream::iter([Ok(started), Ok(end)]).boxed());
        }
        let begun = futures::stream::iter([
            Ok(started),
            Ok(AgentEvent::TextDelta {
                text: format!("did: {order}"),
            }),
        ]);
        if order != "wait" {
            let end = done(DoneStatus::Completed);
            return Ok(begun.chain(futures::stream::iter([Ok(end)])).boxed());
        }
        let end = done(DoneStatus::Interrupted);
        Ok(begun
            .chain(futures::stream::once(async move {
                controls.interrupt.cancelled().await;
                Ok(end)
            }))
            .boxed())
    }
}

fn git(cwd: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

struct Fixture {
    core: EngineCore,
    client: zuse_rpc::RpcClient,
    requests: Arc<Mutex<Vec<RunRequest>>>,
    tree: PathBuf,
    dir: tempfile::TempDir,
}

impl Fixture {
    async fn new(copies_sessions: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-qb", "main"]);
        std::fs::write(repo.join("a.txt"), "one").unwrap();
        std::fs::write(repo.join(".gitignore"), "*.log\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-qm", "initial"]);
        let tree = dir.path().join("tree");
        git(&repo, &["worktree", "add", "-q", tree.to_str().unwrap()]);
        let tree = std::fs::canonicalize(tree).unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let registry = HarnessRegistry::new();
        registry.register(Arc::new(Writer {
            requests: requests.clone(),
            copies_sessions,
        }));
        let core = EngineCore::assemble(
            &dir.path().join("data"),
            Arc::new(registry),
            HarnessId::Mock,
            None,
        )
        .unwrap();
        let client = zuse_rpc::memory_client(core.rpc_service());
        let this = Self {
            core,
            client,
            requests,
            tree,
            dir,
        };
        this.add_chat("chat", &this.tree);
        this
    }

    fn add_chat(&self, id: &str, cwd: &Path) {
        let cwd = Some(cwd.to_str().unwrap().to_owned());
        self.core
            .workspace
            .create_chat(id, None, Some(&self.core.device_id), None, cwd)
            .unwrap();
    }

    /// Send `text` as message `id` and wait until the agent is done.
    async fn send(&self, id: &str, text: &str) {
        self.start(id, text).await;
        self.until(|| !self.core.sessions.has_run("chat") && self.replies() == self.sent())
            .await;
    }

    async fn start(&self, id: &str, text: &str) {
        self.start_in("chat", id, text).await;
    }

    async fn start_in(&self, chat: &str, id: &str, text: &str) {
        let request = RunRequest {
            plan: false,
            mcp: None,
            prompt: text.into(),
            harness: Some(HarnessId::Mock),
            model: None,
            reasoning: None,
            model_options: Default::default(),
            cwd: self.tree.to_str().unwrap().into(),
            sandbox: SandboxLevel::WorkspaceWrite,
            auto_approve: true,
            resume: None,
            attachments: vec![],
            worktree: None,
        };
        self.core
            .sessions
            .dispatch(chat, HarnessId::Mock, request, Some(id.into()))
            .await
            .unwrap();
    }

    async fn until(&self, done: impl Fn() -> bool) {
        tokio::time::timeout(std::time::Duration::from_secs(20), async {
            while !done() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the agent finishes");
    }

    fn entries(&self) -> Vec<zuse_doc::SessionMessageEntry> {
        let handle = self.core.doc_host.open("chat").unwrap();
        handle.doc().read_entries().unwrap()
    }
    fn count(&self, role: zuse_doc::MessageRole) -> usize {
        let settled = |e: &&zuse_doc::SessionMessageEntry| {
            e.role == role && e.status != Some(zuse_doc::MessageStatus::Streaming)
        };
        self.entries().iter().filter(settled).count()
    }
    fn sent(&self) -> usize {
        self.count(zuse_doc::MessageRole::User)
    }
    fn replies(&self) -> usize {
        self.count(zuse_doc::MessageRole::Assistant)
    }

    async fn preview(&self, message: &str) -> RewindPreview {
        let target = json!({"chatId": "chat", "messageId": message});
        self.client.call_as(PREVIEW_REWIND, target).await.unwrap()
    }

    async fn rewind(&self, message: &str, id: &str, files: bool) -> Result<RewindOutcome, String> {
        let request =
            json!({"chatId": "chat", "messageId": message, "rewindId": id, "restoreFiles": files});
        self.call(REWIND_CHAT, request).await
    }
    async fn undo(&self, id: &str) -> Result<RewindOutcome, String> {
        self.call(UNDO_REWIND, json!({"chatId": "chat", "rewindId": id}))
            .await
    }
    async fn call(&self, method: &str, params: Value) -> Result<RewindOutcome, String> {
        self.client
            .call_as(method, params)
            .await
            .map_err(|error| error.to_string())
    }

    fn file(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.tree.join(name)).ok()
    }
    fn last_request(&self) -> RunRequest {
        self.requests.lock().unwrap().last().unwrap().clone()
    }
}

/// Path, status, and lines added and removed since the message.
fn changed(files: &[(&str, &str, u32, u32)]) -> RewindFiles {
    let summary = |&(path, status, additions, deletions): &(&str, &str, u32, u32)| json!({"path": path, "status": status, "additions": additions, "deletions": deletions});
    let files: Vec<_> = files.iter().map(summary).collect();
    serde_json::from_value(json!({"state": "changed", "count": files.len(), "files": files}))
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn chat_files_and_agent_go_back_and_undo_returns_them() {
    let f = Fixture::new(false).await;
    f.send("m1", "write kept.txt first").await;
    f.send("m2", "write new/b.txt second").await;
    f.send("m3", "delete a.txt").await;
    let before = f.entries();
    assert_eq!(
        f.preview("m2").await,
        RewindPreview {
            stops_work: false,
            files: changed(&[("a.txt", "D", 0, 1), ("new/b.txt", "A", 1, 0)]),
        }
    );

    assert_eq!(
        f.rewind("m2", "r1", true).await,
        Ok(RewindOutcome::default())
    );
    assert_eq!(f.entries(), before[..2]);
    assert_eq!(f.file("a.txt").as_deref(), Some("one"));
    assert_eq!(f.file("kept.txt").as_deref(), Some("first"));
    assert!(!f.tree.join("new").exists());
    // Asking again with the same id changes nothing.
    assert_eq!(
        f.rewind("m2", "r1", true).await,
        Ok(RewindOutcome::default())
    );

    assert_eq!(f.undo("r1").await, Ok(RewindOutcome::default()));
    assert_eq!(f.entries(), before);
    assert_eq!(f.file("a.txt"), None);
    assert_eq!(f.file("new/b.txt").as_deref(), Some("second"));

    // This agent can't copy its session: a new one reads what was kept.
    f.rewind("m2", "r2", false).await.unwrap();
    assert_eq!(f.file("new/b.txt").as_deref(), Some("second"));
    f.send("m4", "something else").await;
    let request = f.last_request();
    assert_eq!(request.resume, None);
    assert!(request.prompt.contains("write kept.txt first"));
    assert!(!request.prompt.contains("second"));
    assert!(f.undo("r2").await.is_err(), "something was sent since");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_that_can_copy_its_session_continues_the_copy() {
    let f = Fixture::new(true).await;
    f.send("m1", "first").await;
    f.send("m2", "second").await;
    let handle = f.core.doc_host.open("chat").unwrap();
    let doc = handle.doc();
    doc.update_context_usage(Some(150_000), Some(200_000))
        .unwrap();
    doc.set_cached_until(Some(5)).unwrap();
    let usage = doc.context_usage();
    f.rewind("m2", "r1", false).await.unwrap();
    assert_eq!(doc.context_usage(), None, "that was the longer chat's");
    f.undo("r1").await.unwrap();
    assert_eq!(doc.context_usage(), usage);
    f.send("m3", "third").await;
    assert_eq!(f.last_request().resume.as_deref(), Some("session 0"));
    f.rewind("m3", "r2", false).await.unwrap();
    f.send("m4", "fourth").await;
    let request = f.last_request();
    assert_eq!(request.resume.as_deref(), Some("session 0 before third"));
    assert_eq!(request.prompt, "fourth");
}

#[tokio::test(flavor = "multi_thread")]
async fn going_back_to_the_first_message_empties_the_chat_and_twice_is_one_undo() {
    let f = Fixture::new(true).await;
    f.send("m1", "write a.txt two").await;
    f.send("m2", "write a.txt three").await;
    let before = f.entries();
    f.rewind("m2", "r1", true).await.unwrap();
    assert_eq!(f.file("a.txt").as_deref(), Some("two"));
    f.rewind("m1", "r2", true).await.unwrap();
    assert_eq!(f.file("a.txt").as_deref(), Some("one"));
    assert!(f.entries().is_empty());
    f.undo("r2").await.unwrap();
    assert_eq!(f.entries(), before);
    assert_eq!(f.file("a.txt").as_deref(), Some("three"));
    f.rewind("m1", "r3", true).await.unwrap();
    f.send("m3", "again").await;
    assert_eq!(
        f.last_request().resume,
        None,
        "nothing of it is left to know"
    );
    assert_eq!(f.last_request().prompt, "again");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_edit_between_two_steps_back_stays_whatever_it_says() {
    let f = Fixture::new(true).await;
    f.send("m1", "write a.txt two").await;
    f.send("m2", "write a.txt three").await;
    f.rewind("m2", "r1", true).await.unwrap();
    // By hand to what the next step back would write.
    std::fs::write(f.tree.join("a.txt"), "one").unwrap();
    f.rewind("m1", "r2", true).await.unwrap();
    assert_eq!(f.undo("r2").await.unwrap().not_restored, ["a.txt"]);
    assert_eq!(f.file("a.txt").as_deref(), Some("one"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_step_back_that_fails_leaves_the_one_before_it() {
    let f = Fixture::new(true).await;
    f.send("m1", "write a.txt two").await;
    f.send("m2", "write a.txt three").await;
    let before = f.entries();
    f.rewind("m2", "r1", true).await.unwrap();
    // What was removed can't be saved.
    let records = f.dir.path().join("data/rewinds");
    let aside = f.dir.path().join("aside");
    std::fs::rename(&records, &aside).unwrap();
    std::fs::write(&records, "").unwrap();
    assert!(f.rewind("m1", "r2", true).await.is_err());
    assert_eq!(f.entries(), before[..2]);
    assert_eq!(f.file("a.txt").as_deref(), Some("two"));
    std::fs::remove_file(&records).unwrap();
    std::fs::rename(&aside, &records).unwrap();
    f.undo("r1").await.unwrap();
    assert_eq!(f.entries(), before);
    assert_eq!(f.file("a.txt").as_deref(), Some("three"));
}

#[tokio::test(flavor = "multi_thread")]
async fn undo_waits_until_the_files_can_return() {
    let f = Fixture::new(true).await;
    f.send("m1", "write a.txt two").await;
    f.rewind("m1", "r1", true).await.unwrap();
    let away = f.tree.with_extension("away");
    std::fs::rename(&f.tree, &away).unwrap();
    assert!(f.undo("r1").await.is_err());
    std::fs::rename(&away, &f.tree).unwrap();

    f.add_chat("other", &f.tree);
    f.start_in("other", "o1", "wait").await;
    f.until(|| f.core.sessions.has_run("other")).await;
    assert!(f.undo("r1").await.is_err());
    assert!(f.entries().is_empty(), "nothing returned halfway");
    assert_eq!(f.file("a.txt").as_deref(), Some("one"));
    f.core.sessions.interrupt("other").await.unwrap();
    let idle = async { while f.undo("r1").await.is_err() {} };
    tokio::time::timeout(std::time::Duration::from_secs(20), idle)
        .await
        .expect("the other chat is done");
    assert_eq!(f.file("a.txt").as_deref(), Some("two"));
}

#[tokio::test(flavor = "multi_thread")]
async fn undo_that_comes_too_late_stops_nothing() {
    let f = Fixture::new(true).await;
    f.send("m1", "first").await;
    f.send("m2", "second").await;
    f.rewind("m2", "r1", false).await.unwrap();
    f.start("m3", "wait").await;
    f.until(|| f.core.sessions.has_run("chat") && f.entries().len() == 4)
        .await;
    assert!(f.undo("r1").await.is_err());
    assert!(f.core.sessions.has_run("chat"));
}

#[tokio::test(flavor = "multi_thread")]
async fn kept_messages_stay_owed_until_the_agent_reads_them() {
    let f = Fixture::new(false).await;
    f.send("m1", "remember blue").await;
    f.send("m2", "second").await;
    f.rewind("m2", "r1", false).await.unwrap();
    for (id, order) in [("m3", "stop before reading"), ("m4", "answer")] {
        f.start(id, order).await;
        f.until(|| !f.core.sessions.has_run("chat")).await;
        assert!(f.last_request().prompt.contains("remember blue"), "{id}");
    }
    f.start("m5", "again").await;
    f.until(|| !f.core.sessions.has_run("chat")).await;
    assert_eq!(f.last_request().prompt, "again");
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_without_a_copy_is_overwritten() {
    let f = Fixture::new(false).await;
    f.send("m1", "write notes.log ignored").await;
    f.send("m2", "write b.txt two").await;
    // The agent makes room for an ignored file where a tracked one was.
    std::fs::remove_file(f.tree.join("a.txt")).unwrap();
    std::fs::create_dir(f.tree.join("a.txt")).unwrap();
    std::fs::write(f.tree.join("a.txt/own.log"), "mine").unwrap();
    let head = git(&f.tree, &["rev-parse", "HEAD"]);
    let outcome = f.rewind("m2", "r1", true).await.unwrap();
    assert_eq!(outcome.not_restored, ["a.txt"]);
    assert_eq!(f.file("a.txt/own.log").as_deref(), Some("mine"));
    assert_eq!(f.file("notes.log").as_deref(), Some("ignored"));
    assert_eq!(f.file("b.txt"), None);
    assert_eq!(git(&f.tree, &["rev-parse", "HEAD"]), head);

    // Edits made after going back stay when that is undone.
    std::fs::write(f.tree.join("b.txt"), "by hand").unwrap();
    let outcome = f.undo("r1").await.unwrap();
    assert_eq!(outcome.not_restored, ["b.txt"]);
    assert_eq!(f.file("b.txt").as_deref(), Some("by hand"));
}

#[tokio::test(flavor = "multi_thread")]
async fn commits_stay_and_staged_changes_return() {
    let f = Fixture::new(false).await;
    f.send("m1", "write a.txt two").await;
    f.send("m2", "commit").await;
    f.send("m3", "write a.txt three").await;
    git(&f.tree, &["add", "a.txt"]);
    let head = git(&f.tree, &["rev-parse", "HEAD"]);
    f.rewind("m1", "r1", true).await.unwrap();
    assert_eq!(f.file("a.txt").as_deref(), Some("one"));
    assert_eq!(git(&f.tree, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(&f.tree, &["diff", "--cached", "--name-only"]), "");
    f.undo("r1").await.unwrap();
    assert_eq!(f.file("a.txt").as_deref(), Some("three"));
    assert_eq!(git(&f.tree, &["diff", "--cached", "--name-only"]), "a.txt");
}

#[tokio::test(flavor = "multi_thread")]
async fn files_stay_where_putting_them_back_could_hurt() {
    let f = Fixture::new(false).await;
    f.send("m1", "write a.txt two").await;
    let unavailable = |reason| RewindFiles::Unavailable { reason };
    f.add_chat("other", &f.tree);
    assert_eq!(
        f.preview("m1").await.files,
        unavailable(FilesReason::Shared)
    );
    let before = f.entries();
    assert!(f.rewind("m1", "r1", true).await.is_err());
    assert_eq!(f.entries(), before, "a refusal changes nothing");
    assert_eq!(f.file("a.txt").as_deref(), Some("two"));
    f.core.workspace.set_chat_archived("other", true).unwrap();
    assert_eq!(
        f.preview("m1").await.files,
        changed(&[("a.txt", "M", 1, 1)])
    );

    let project = f.tree.parent().unwrap().join("repo");
    f.add_chat("project", &project);
    let handle = f.core.doc_host.open("project").unwrap();
    handle.doc().push_message(&before[0]).unwrap();
    let preview: RewindPreview = f
        .client
        .call_as(
            PREVIEW_REWIND,
            json!({"chatId": "project", "messageId": "m1"}),
        )
        .await
        .unwrap();
    assert_eq!(preview.files, unavailable(FilesReason::NotAWorktree));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_running_turn_is_stopped_first() {
    let f = Fixture::new(true).await;
    f.send("m1", "first").await;
    f.start("m2", "wait").await;
    f.until(|| f.core.sessions.has_run("chat") && f.entries().len() == 4)
        .await;
    assert!(f.preview("m2").await.stops_work);
    f.rewind("m2", "r1", false).await.unwrap();
    assert!(!f.core.sessions.has_run("chat"));
    assert_eq!(f.entries().len(), 2);
    // Nothing the stopped turn still had to say arrives afterwards.
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(f.entries().len(), 2);
    f.send("m3", "third").await;
    assert_eq!(
        f.last_request().resume.as_deref(),
        Some("session 0 before wait")
    );
}
