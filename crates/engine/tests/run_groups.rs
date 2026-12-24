//! One prompt sent to several models: a chat and a worktree each from one
//! commit, failing apart, one kept and the rest archived, across restarts.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;
use serde_json::{Value, json};
use zuse_engine::{EngineCore, EngineProfile, HarnessRegistry};
use zuse_protocol::run_groups::{RunGroup, RunGroupMember, RunGroupState, RunGroupStatus};
use zuse_protocol::{
    AgentEvent, Chat, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SteeringMode,
};
use zuse_providers::{Harness, HarnessError, RunControls};
use zuse_rpc::methods;

const PROMPT: &str = "Add a greeting";
const SPACE: &str = "space-run-group";

#[derive(Clone, Debug)]
struct Seen {
    model: String,
    prompt: String,
    cwd: String,
    attachments: Vec<String>,
}

/// Writes `<model>.txt` into its folder and answers. `broken` hits its
/// account's limit; `slow` never ends its first turn.
struct Fixture {
    seen: Arc<Mutex<Vec<Seen>>>,
}

#[async_trait]
impl Harness for Fixture {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Fixture"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::TurnBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[ReasoningLevel::Medium]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        _controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let model = request.model.clone().unwrap_or_default();
        let done = |status, error: Option<&str>| {
            Ok(AgentEvent::Done {
                status,
                result: None,
                error: error.map(str::to_owned),
                session_id: Some(format!("sess-{model}")),
            })
        };
        // Naming a chat is a run too; it leaves no trace here.
        if !request.prompt.starts_with(PROMPT) && !request.prompt.starts_with("Follow up") {
            return Ok(futures::stream::iter(vec![done(DoneStatus::Completed, None)]).boxed());
        }
        self.seen.lock().unwrap().push(Seen {
            model: model.clone(),
            prompt: request.prompt.clone(),
            cwd: request.cwd.clone(),
            attachments: request.attachments.clone(),
        });
        let started = Ok(AgentEvent::SessionStarted {
            harness: HarnessId::Mock,
            model: model.clone(),
            tools: vec![],
            cwd: request.cwd.clone(),
            session_id: format!("sess-{model}"),
            assistant_message_id: format!("a-{model}"),
        });
        let mut events = vec![started];
        if model == "broken" {
            events.push(done(DoneStatus::Errored, Some("Usage limit reached")));
            return Ok(futures::stream::iter(events).boxed());
        }
        std::fs::write(
            Path::new(&request.cwd).join(format!("{model}.txt")),
            "one\ntwo\n",
        )
        .unwrap();
        events.push(Ok(AgentEvent::TextDelta {
            text: format!("{model} answered: {}", request.prompt),
        }));
        if model == "slow" && request.prompt.starts_with(PROMPT) {
            return Ok(futures::stream::iter(events)
                .chain(futures::stream::pending())
                .boxed());
        }
        events.push(done(DoneStatus::Completed, None));
        Ok(futures::stream::iter(events).boxed())
    }
}

fn git(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

struct Rig {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    repo: PathBuf,
    seen: Arc<Mutex<Vec<Seen>>>,
    core: EngineCore,
}

fn assemble(root: &Path, seen: &Arc<Mutex<Vec<Seen>>>) -> EngineCore {
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(Fixture { seen: seen.clone() }));
    EngineCore::assemble(
        &root.join("data"),
        Arc::new(registry),
        HarnessId::Mock,
        None,
    )
    .expect("engine core assembles")
}

impl Rig {
    async fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-b", "main"]);
        git(&repo, &["config", "user.email", "t@example.com"]);
        git(&repo, &["config", "user.name", "Test"]);
        std::fs::write(repo.join("README.md"), "hello\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "init"]);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let core = assemble(&root, &seen);
        core.workspace
            .create_space(
                SPACE,
                &core.device_id,
                &repo.to_string_lossy(),
                Some("Repo".into()),
                true,
            )
            .unwrap();
        let rig = Self {
            _tmp: tmp,
            root,
            repo,
            seen,
            core,
        };
        rig.call(
            methods::SET_WORKTREE_SETTINGS,
            json!({"useCustomDirectory": true, "customDirectory": rig.root.join("worktrees")}),
        )
        .await
        .unwrap();
        rig
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        zuse_rpc::memory_client(self.core.rpc_service())
            .call(method, params)
            .await
            .map_err(|error| error.to_string())
    }

    async fn start(&self, models: &[&str]) -> RunGroup {
        let value = self
            .call(methods::START_RUN_GROUP, start_params(models))
            .await
            .expect("the group starts");
        serde_json::from_value(value).unwrap()
    }

    async fn resolve(&self, winner: Option<&str>) -> Result<Value, String> {
        self.call(
            methods::RESOLVE_RUN_GROUP,
            json!({"groupId": "group", "winner": winner}),
        )
        .await
    }

    fn groups(&self) -> Vec<RunGroup> {
        self.core.rpc_service();
        self.core.run_groups.subscribe().borrow().clone()
    }

    fn member(&self, model: &str) -> RunGroupMember {
        self.groups()[0]
            .member(model)
            .cloned()
            .expect("a candidate")
    }

    fn chat(&self, id: &str) -> Chat {
        self.core.workspace.chat(id).unwrap().expect("a chat")
    }

    async fn wait(&self, what: &str, mut ready: impl FnMut(&Self) -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        while !ready(self) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for {what}: {:#?}",
                self.groups()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn wait_status(&self, model: &str, status: RunGroupStatus) {
        self.wait(&format!("{model} {status:?}"), |rig| {
            rig.member(model).status == status
        })
        .await;
    }

    async fn restart(mut self, edit: impl FnOnce(&mut Value)) -> Self {
        self.core.shutdown().await;
        let path = EngineProfile::local(&self.root.join("data"))
            .unwrap()
            .store_root()
            .join("run-groups.json");
        let mut saved = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_else(|| json!([]));
        edit(&mut saved);
        std::fs::write(&path, saved.to_string()).unwrap();
        let (root, seen) = (self.root.clone(), self.seen.clone());
        let Self {
            _tmp, repo, core, ..
        } = self;
        drop(core);
        self = Self {
            core: assemble(&root, &seen),
            _tmp,
            root,
            repo,
            seen,
        };
        self
    }
}

/// Each model's chat id is its name.
fn start_params(models: &[&str]) -> Value {
    json!({
        "groupId": "group",
        "spaceId": SPACE,
        "prompt": PROMPT,
        "attachments": ["/tmp/notes.txt"],
        "picks": models.iter().map(|model| json!({
            "chatId": model,
            "config": {"harness": "mock", "model": model, "reasoning": null, "sandbox": "workspace-write"},
        })).collect::<Vec<_>>(),
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn every_model_gets_the_same_prompt_in_its_own_worktree_of_one_commit() {
    let rig = Rig::new().await;
    let base = git(&rig.repo, &["rev-parse", "HEAD"]);
    // Work that is not committed stays in the project folder.
    std::fs::write(rig.repo.join("draft.txt"), "mine\n").unwrap();
    let group = rig.start(&["one", "two", "three"]).await;
    assert_eq!(group.base, base);
    assert_eq!(group.lead, "one");
    // The branch moving on does not change what later worktrees start from.
    git(&rig.repo, &["commit", "--allow-empty", "-m", "later"]);
    for model in ["one", "two", "three"] {
        rig.wait_status(model, RunGroupStatus::Finished).await;
        let member = rig.member(model);
        assert_eq!(member.message, Some(format!("{model} answered: {PROMPT}")));
        let changes = member.changes.expect("changes against the base");
        assert_eq!(
            (changes.files, changes.additions, changes.deletions),
            (1, 2, 0)
        );
        // Naming the chat renames its branch, and HEAD is gone while it does.
        rig.wait("the chat's name", |rig| rig.chat(model).title.is_some())
            .await;
        let cwd = PathBuf::from(rig.chat(model).cwd.unwrap());
        assert!(cwd.starts_with(rig.root.join("worktrees")), "{cwd:?}");
        assert_eq!(git(&cwd, &["rev-parse", "HEAD"]), base);
        assert!(!cwd.join("draft.txt").exists());
    }
    let seen = rig.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 3);
    let mut models: Vec<_> = seen.iter().map(|s| s.model.as_str()).collect();
    models.sort_unstable();
    assert_eq!(models, ["one", "three", "two"]);
    let folders: std::collections::HashSet<_> = seen.iter().map(|s| s.cwd.clone()).collect();
    assert_eq!(folders.len(), 3, "one worktree each");
    assert!(
        seen.iter()
            .all(|s| s.prompt == PROMPT && s.attachments == ["/tmp/notes.txt"])
    );
    // Every candidate is a thread of its own, so all agents get the same tools.
    for model in ["one", "two", "three"] {
        assert!(rig.chat(model).is_top_level());
    }
    // A retry after a lost reply finds the same group.
    assert_eq!(rig.start(&["one", "two", "three"]).await.id, "group");
    assert_eq!(rig.groups().len(), 1);
    assert_eq!(rig.seen.lock().unwrap().len(), 3);
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn one_failing_model_leaves_the_others_and_can_be_followed_up() {
    let rig = Rig::new().await;
    rig.start(&["good", "broken"]).await;
    rig.wait_status("good", RunGroupStatus::Finished).await;
    rig.wait_status("broken", RunGroupStatus::Failed).await;
    let broken = rig.member("broken");
    assert_eq!(broken.error.as_deref(), Some("Usage limit reached"));
    assert_eq!(rig.member("good").error, None);
    assert!(rig.groups()[0].is_open());

    rig.call(
        methods::QUEUE_COMMAND,
        json!({"chatId": "good", "command": {"kind": "run", "messageId": "more", "request": {
            "prompt": "Follow up", "harness": "mock", "model": "good", "reasoning": null,
            "cwd": rig.chat("good").cwd, "sandbox": "workspace-write", "resume": null,
        }}}),
    )
    .await
    .unwrap();
    rig.wait("the follow-up answer", |rig| {
        rig.member("good").message.as_deref() == Some("good answered: Follow up")
    })
    .await;
    assert_eq!(
        rig.seen.lock().unwrap().len(),
        3,
        "only one model was asked"
    );

    for picks in [&["good"][..], &["a", "b", "c", "d", "e", "f"], &["a", "a"]] {
        let mut params = start_params(picks);
        params["groupId"] = json!("refused");
        assert!(rig.call(methods::START_RUN_GROUP, params).await.is_err());
    }
    assert_eq!(rig.groups().len(), 1);
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn keeping_one_archives_the_rest_and_a_loser_can_be_restored() {
    let rig = Rig::new().await;
    rig.start(&["first", "second", "slow"]).await;
    rig.wait_status("first", RunGroupStatus::Finished).await;
    rig.wait_status("second", RunGroupStatus::Finished).await;
    rig.wait_status("slow", RunGroupStatus::Running).await;
    rig.wait("the slow turn", |rig| rig.seen.lock().unwrap().len() == 3)
        .await;
    let cwd = |id: &str| PathBuf::from(rig.chat(id).cwd.unwrap());
    let (kept, lost) = (cwd("second"), cwd("first"));

    let reply = rig.resolve(Some("second")).await.unwrap();
    assert_eq!(reply["group"]["state"], "kept");
    assert_eq!(reply["group"]["winner"], "second");
    assert!(reply["notArchived"].is_null(), "{reply}");
    let winner = rig.chat("second");
    assert!(!winner.archived);
    assert!(kept.join("second.txt").exists());
    for loser in ["first", "slow"] {
        assert!(rig.chat(loser).archived, "{loser} is archived");
    }
    assert!(!lost.exists(), "its worktree was removed");
    // The choice is final, and repeating it is harmless.
    assert!(rig.resolve(Some("second")).await.is_ok());
    assert!(rig.resolve(Some("first")).await.is_err());
    // Clients keep only what tells the archived chats apart.
    let past = &rig.groups()[0];
    assert_eq!((past.prompt.as_str(), past.members.len()), ("", 3));
    assert!(past.members.iter().all(|member| member.message.is_none()));

    rig.call(
        methods::MUTATE,
        json!({"op": "setChatArchived", "chatId": "first", "archived": false}),
    )
    .await
    .unwrap();
    assert!(!rig.chat("first").archived);
    assert_eq!(
        std::fs::read_to_string(lost.join("first.txt")).unwrap(),
        "one\ntwo\n"
    );
    assert!(rig.chat("slow").archived, "only the restored one returned");
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_choice_can_be_undone_and_made_again() {
    let rig = Rig::new().await;
    rig.start(&["one", "two", "three"]).await;
    for model in ["one", "two", "three"] {
        rig.wait_status(model, RunGroupStatus::Finished).await;
    }
    let cwd = |id: &str| PathBuf::from(rig.chat(id).cwd.unwrap());
    let reopen = || rig.call(methods::REOPEN_RUN_GROUP, json!({"groupId": "group"}));
    for winner in [Some("two"), None] {
        rig.resolve(winner).await.unwrap();
        assert!(rig.chat("one").archived && !cwd("one").exists());

        reopen().await.unwrap();
        let group = &rig.groups()[0];
        assert!(group.is_open() && group.winner.is_none());
        assert_eq!(group.prompt, PROMPT);
        for model in ["one", "two", "three"] {
            assert!(!rig.chat(model).archived);
            assert!(cwd(model).join(format!("{model}.txt")).exists());
            rig.wait("the answer to be compared again", |rig| {
                rig.member(model).message.is_some()
            })
            .await;
        }
    }
    rig.resolve(Some("three")).await.unwrap();
    assert!(!rig.chat("three").archived && rig.chat("two").archived);
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn archiving_the_thread_from_any_of_its_conversations_keeps_none() {
    let rig = Rig::new().await;
    rig.start(&["one", "two"]).await;
    for model in ["one", "two"] {
        rig.wait_status(model, RunGroupStatus::Finished).await;
    }
    let folders = ["one", "two"].map(|id| PathBuf::from(rig.chat(id).cwd.unwrap()));
    rig.call(
        methods::CREATE_THREAD_SESSION,
        json!({"chatId": "aside", "threadId": "one"}),
    )
    .await
    .unwrap();
    rig.call(
        methods::MUTATE,
        json!({"op": "setChatArchived", "chatId": "aside", "archived": true}),
    )
    .await
    .unwrap();
    assert_eq!(rig.groups()[0].state, RunGroupState::Closed);
    for (id, folder) in ["one", "two"].into_iter().zip(&folders) {
        assert!(rig.chat(id).archived);
        assert!(!folder.exists(), "{id}'s worktree was removed");
    }
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_candidates_leaves_a_live_one_as_the_thread_row() {
    let rig = Rig::new().await;
    rig.start(&["one", "two", "three", "four"]).await;
    for model in ["one", "two", "three", "four"] {
        rig.wait_status(model, RunGroupStatus::Finished).await;
    }
    let cwd = |id: &str| PathBuf::from(rig.chat(id).cwd.unwrap());
    let (first, three, last) = (cwd("one"), cwd("three"), cwd("four"));
    let delete = |id: &'static str| {
        rig.call(
            methods::MUTATE,
            json!({"op": "forceDeleteChat", "chatId": id}),
        )
    };
    let archive = |id: &'static str| {
        rig.call(
            methods::MUTATE,
            json!({"op": "setChatArchived", "chatId": id, "archived": true}),
        )
    };
    delete("four").await.unwrap();
    assert!(!last.exists(), "its worktree goes with it");
    assert_eq!(rig.groups()[0].lead, "one");
    // Archiving one candidate leaves the others to compare.
    archive("two").await.unwrap();
    assert!(rig.groups()[0].is_open());
    delete("one").await.unwrap();
    assert!(!first.exists());
    let group = &rig.groups()[0];
    assert_eq!((group.lead.as_str(), group.members.len()), ("three", 2));
    assert!(three.exists());

    archive("three").await.unwrap();
    assert_eq!(rig.groups()[0].state, RunGroupState::Closed);
    assert!(rig.chat("two").archived && rig.chat("three").archived);
    assert!(!three.exists());

    rig.call(
        methods::MUTATE,
        json!({"op": "deleteSpace", "spaceId": SPACE}),
    )
    .await
    .unwrap();
    assert!(rig.groups().is_empty(), "removing the project forgets it");
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restart_keeps_the_group_and_its_results() {
    let rig = Rig::new().await;
    rig.start(&["good", "slow"]).await;
    rig.wait_status("good", RunGroupStatus::Finished).await;
    rig.wait("the slow turn", |rig| rig.seen.lock().unwrap().len() == 2)
        .await;
    let before = rig.member("good");

    let rig = rig.restart(|_| {}).await;
    let good = rig.member("good");
    assert_eq!(good.message, before.message);
    assert_eq!(good.changes, before.changes);
    assert!(rig.groups()[0].is_open());
    rig.resolve(Some("good")).await.unwrap();
    assert!(!rig.chat("good").archived);
    assert!(rig.chat("slow").archived);
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restart_finishes_a_launch_and_a_choice_that_were_cut_short() {
    // The group was saved, and the engine ended before the chats existed.
    let rig = Rig::new().await;
    let base = git(&rig.repo, &["rev-parse", "HEAD"]);
    let launch = start_params(&["one", "two"]);
    let members: Vec<_> = launch["picks"].as_array().unwrap().clone();
    let rig = rig
        .restart(|saved| {
            *saved = json!([{
                "group": {
                    "id": "group", "spaceId": SPACE, "prompt": PROMPT, "base": base,
                    "state": "open", "lead": "one", "members": members,
                    "createdAt": "2026-01-01T00:00:00Z",
                },
                "launch": launch,
            }]);
        })
        .await;
    for model in ["one", "two"] {
        rig.wait_status(model, RunGroupStatus::Finished).await;
    }
    assert_eq!(rig.seen.lock().unwrap().len(), 2);

    // The choice was saved, and the engine ended before archiving.
    let rig = rig
        .restart(|saved| {
            saved[0]["group"]["state"] = json!("kept");
            saved[0]["group"]["winner"] = json!("one");
            saved[0]["choosing"] = json!(true);
        })
        .await;
    rig.core.rpc_service();
    rig.wait("the other chat to be archived", |rig| {
        rig.chat("two").archived
    })
    .await;
    assert!(!rig.chat("one").archived);
    assert_eq!(rig.seen.lock().unwrap().len(), 2, "no second launch");
    rig.core.shutdown().await;
}
