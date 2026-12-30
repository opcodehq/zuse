//! Stacks and the queue against a fake GitHub: `gh` answers from a list of
//! pull requests whose branches live in a real bare repository, so rebases,
//! pushes and merges are Git's own.
use super::{
    super::{ProcessOutput, ProcessRequest, ProcessRunError, ProcessRunner},
    git::Repository,
    host::{ChatCheckout, Host},
    queue::Schedule,
    *,
};
use serde_json::json;
use std::{collections::HashMap, process::Command};
use zuse_protocol::{
    ChangeRequestMergeMethod as Method, Worktree,
    pull_request_flows::{MergeQueueState as State, MergeService, RestackState, RestackStep},
};

fn sh(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgSign=false",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

#[derive(Clone)]
struct Pr {
    number: u64,
    head: String,
    base: String,
    state: &'static str,
    draft: bool,
    review: &'static str,
    /// GitHub keeps the head of a finished pull request.
    kept: Option<String>,
    /// It comes from someone else's copy of the repository.
    fork: bool,
}

#[derive(Default)]
struct Github {
    prs: Vec<Pr>,
    /// Check state per commit; anything else has passed.
    checks: HashMap<String, &'static str>,
    /// New commits start with this check state.
    fresh: Option<&'static str>,
    writes: Vec<String>,
    lose_merge_receipt: bool,
    /// How often GitHub fails to say which merge queue a branch has.
    failing_queue_reads: usize,
    /// Merge requests that fail before anything happens.
    failing_merges: usize,
    /// A pull request's base can't be changed.
    fixed_bases: bool,
    /// A branch has to have the latest base before it can merge.
    strict: bool,
    /// `main` merges through GitHub's own queue.
    own_queue: bool,
    /// How often GitHub refuses to take one out of its queue.
    locked: usize,
    /// Whoever merges finds the base changed to this one.
    merges_into: Option<&'static str>,
    /// Happens while two branches are being compared.
    on_compare: Option<Box<dyn FnOnce() + Send>>,
    /// Opening a pull request is refused with this reason.
    refuse: Option<&'static str>,
    in_queue: HashMap<u64, &'static str>,
    stacks: Vec<Vec<u64>>,
}

/// What `gh` 2.45, the one Ubuntu 24.04 ships, says about a newer command.
const OLD_GH: &str = "unknown command \"COMMAND\" for \"gh pr\"\n\nUsage:  gh pr <command> [flags]\n\nAvailable commands:\n  checkout\n  merge\n  view\n";

struct FakeGithub {
    bare: PathBuf,
    state: Mutex<Github>,
}

impl FakeGithub {
    fn head(&self, pr: &Pr) -> String {
        pr.kept.clone().unwrap_or_else(|| {
            sh(
                &self.bare,
                &["rev-parse", &format!("refs/heads/{}", pr.head)],
            )
        })
    }

    fn behind(&self, pr: &Pr) -> bool {
        let new = format!("{}..refs/heads/{}", self.head(pr), pr.base);
        pr.state == "OPEN" && sh(&self.bare, &["rev-list", "--count", &new]) != "0"
    }

    fn rest(&self, github: &Github, pr: &Pr) -> Value {
        let stack = github.stacks.iter().position(|s| s.contains(&pr.number));
        json!({
            "number": pr.number,
            "state": if pr.state == "OPEN" { "open" } else { "closed" },
            "merged_at": (pr.state == "MERGED").then_some("2026-01-01T00:00:00Z"),
            "base": { "ref": pr.base, "repo": { "full_name": "acme/app", "default_branch": "main" } },
            "head": {
                "ref": pr.head, "sha": self.head(pr),
                "repo": { "full_name": if pr.fork { "someone/app" } else { "acme/app" } },
            },
            "stack": stack.map(|ix| json!({ "number": 900 + ix })),
            "mergeable_state": if github.strict && self.behind(pr) { "behind" } else { "clean" },
        })
    }

    /// The tree of merging `head` into `base`, or `None` when they conflict.
    fn merged_tree(&self, base: &str, head: &str) -> Option<String> {
        let output = Command::new("git")
            .args(["merge-tree", "--write-tree", base, head])
            .current_dir(&self.bare)
            .output()
            .unwrap();
        output.status.success().then(|| {
            String::from_utf8(output.stdout)
                .unwrap()
                .lines()
                .next()
                .unwrap()
                .to_owned()
        })
    }

    fn api(&self, github: &mut Github, args: &[String], body: Value) -> Result<Value, String> {
        if args[0] == "graphql" {
            let field = |name: &str| {
                args.iter()
                    .find_map(|a| a.strip_prefix(&format!("{name}=")))
                    .unwrap_or_default()
                    .to_owned()
            };
            let query = field("query");
            if query.contains("dequeuePullRequest") {
                let number = field("id").parse().unwrap();
                if github.locked > 0 {
                    github.locked -= 1;
                    return Err("The pull request is locked".into());
                }
                github.in_queue.remove(&number);
                github.writes.push(format!("dequeue {number}"));
                return Ok(json!({}));
            }
            let Ok(number) = field("number").parse::<u64>() else {
                return Ok(json!({ "data": { "repository": { "nameWithOwner": "acme/app" } } }));
            };
            let pr = github
                .prs
                .iter()
                .find(|p| p.number == number)
                .unwrap()
                .clone();
            if query.contains("isMergeQueueEnabled") && github.failing_queue_reads > 0 {
                github.failing_queue_reads -= 1;
                return Err("HTTP 502: Bad gateway".into());
            }
            if query.contains("isMergeQueueEnabled") {
                return Ok(json!({ "data": { "repository": { "pullRequest": {
                    "id": number.to_string(),
                    "isMergeQueueEnabled": github.own_queue && pr.base == "main",
                    "autoMergeRequest": null,
                    "mergeQueueEntry": github.in_queue.get(&number)
                        .map(|state| json!({ "state": state, "position": 4 })),
                } } } }));
            }
            let head = self.head(&pr);
            let state = github.checks.get(&head).copied().unwrap_or("SUCCESS");
            let conclusion = if state == "PENDING" { "" } else { state };
            return Ok(
                json!({ "data": { "viewer": { "login": "me" }, "repository": {
                "defaultBranchRef": { "name": "main" },
                "pullRequests": {
                    "pageInfo": { "hasNextPage": false },
                    "nodes": github.prs.iter().filter(|p| p.state == "OPEN").map(|p| json!({
                        "number": p.number, "title": format!("Change {}", p.number),
                        "url": url(p.number), "headRefName": p.head, "baseRefName": p.base,
                        "isDraft": p.draft, "isCrossRepository": false,
                    })).collect::<Vec<_>>(),
                },
                "pullRequest": {
                    "headRefOid": head, "baseRefOid": sh(&self.bare, &["rev-parse", "main"]),
                    "statusCheckRollup": {
                        // GitHub still answers for an older commit.
                        "commit": { "oid": if state == "UNKNOWN" { "0".repeat(40) } else { head.clone() } },
                        "state": state,
                        "contexts": {
                            "totalCount": 1,
                            "nodes": [{ "name": "build", "status": "COMPLETED", "conclusion": conclusion }],
                        },
                    },
                },
            } } }),
            );
        }
        let method = args
            .iter()
            .position(|a| a == "--method")
            .map_or("GET", |ix| args[ix + 1].as_str());
        let endpoint = args
            .iter()
            .map(|a| a.strip_prefix("https://api.github.com/").unwrap_or(a))
            .find(|a| a.starts_with("repos/"))
            .unwrap();
        let path = endpoint
            .strip_prefix("repos/acme/app")
            .unwrap()
            .replace("%2F", "/");
        if method != "GET" {
            github.writes.push(format!("{method} {path} {body}"));
        }
        if path.is_empty() {
            return Ok(json!({ "full_name": "acme/app", "default_branch": "main" }));
        }
        if let Some(branch) = path.strip_prefix("/branches/") {
            let sha = sh(&self.bare, &["rev-parse", &format!("refs/heads/{branch}")]);
            return Ok(json!({ "commit": { "sha": sha } }));
        }
        if let Some(range) = path.strip_prefix("/compare/") {
            let range = range.strip_suffix("?per_page=1").unwrap();
            if let Some(act) = github.on_compare.take() {
                act();
            }
            let count = sh(&self.bare, &["rev-list", "--left-right", "--count", range]);
            let (behind, ahead) = count.split_once('\t').unwrap();
            let base = range.split("...").next().unwrap();
            return Ok(json!({
                "behind_by": behind.parse::<u64>().unwrap(),
                "ahead_by": ahead.parse::<u64>().unwrap(),
                "base_commit": { "sha": sh(&self.bare, &["rev-parse", base]) },
            }));
        }
        if let Some(branch) = path.strip_prefix("/pulls?state=all&per_page=20&head=acme:") {
            let found = github.prs.iter().filter(|p| p.head == branch);
            return Ok(found.map(|p| self.rest(github, p)).collect());
        }
        if let Some(branch) = path.strip_prefix("/pulls?state=closed&per_page=20&base=") {
            let found = github
                .prs
                .iter()
                .filter(|p| p.base == branch && p.state != "OPEN");
            return Ok(found.map(|p| self.rest(github, p)).collect());
        }
        if path == "/pulls"
            && let Some(reason) = github.refuse
        {
            return Err(reason.into());
        }
        if path == "/pulls" {
            let number = github.prs.iter().map(|p| p.number).max().unwrap_or(0) + 1;
            let text = |name: &str| body[name].as_str().unwrap().to_owned();
            let pr = Pr {
                number,
                head: text("head"),
                base: text("base"),
                state: "OPEN",
                draft: body["draft"].as_bool().unwrap(),
                review: "",
                kept: None,
                fork: false,
            };
            let sha = self.head(&pr);
            github.prs.push(pr);
            return Ok(json!({ "html_url": url(number), "head": { "sha": sha } }));
        }
        if let Some(number) = path
            .strip_prefix("/pulls/")
            .and_then(|rest| rest.strip_suffix("/update-branch"))
        {
            assert_eq!(method, "PUT");
            let number: u64 = number.parse().unwrap();
            let pr = github
                .prs
                .iter()
                .find(|p| p.number == number)
                .unwrap()
                .clone();
            let expected = args
                .iter()
                .find_map(|arg| arg.strip_prefix("expected_head_sha="));
            return self.update_branch(github, &pr, expected);
        }
        if let Some(number) = path.strip_prefix("/pulls/") {
            let number: u64 = number.parse().unwrap();
            if method == "PATCH" && github.fixed_bases {
                return Err("HTTP 502: Bad gateway".into());
            }
            if method == "PATCH" {
                let pr = github.prs.iter_mut().find(|p| p.number == number).unwrap();
                pr.base = body["base"].as_str().unwrap().to_owned();
            }
            let pr = github.prs.iter().find(|p| p.number == number).unwrap();
            return Ok(self.rest(github, pr));
        }
        let numbers =
            || -> Vec<u64> { serde_json::from_value(body["pull_requests"].clone()).unwrap() };
        if path == "/stacks" {
            github.stacks.push(numbers());
            return Ok(json!({ "number": 899 + github.stacks.len() }));
        }
        if let Some(rest) = path.strip_prefix("/stacks/") {
            let ix = rest.trim_end_matches("/add").parse::<usize>().unwrap() - 900;
            if rest.ends_with("/add") {
                github.stacks[ix].extend(numbers());
            }
            let prs: Vec<_> = github.stacks[ix]
                .iter()
                .map(|n| json!({ "number": n }))
                .collect();
            return Ok(json!({ "number": 900 + ix, "pull_requests": prs }));
        }
        Err(format!("unexpected request {method} {path}"))
    }

    fn pr(&self, github: &mut Github, args: &[String]) -> Result<Value, String> {
        let number: u64 = args[1].rsplit('/').next().unwrap().parse().unwrap();
        let ix = github.prs.iter().position(|p| p.number == number).unwrap();
        let pr = github.prs[ix].clone();
        let head = self.head(&pr);
        let base = format!("refs/heads/{}", pr.base);
        if args[0] == "view" {
            let exists = Command::new("git")
                .args(["rev-parse", "--verify", "--quiet", &base])
                .current_dir(&self.bare)
                .output()
                .unwrap()
                .status
                .success();
            let clean = pr.state != "OPEN" || !exists || self.merged_tree(&base, &head).is_some();
            return Ok(json!({
                "title": format!("Change {number}"), "url": url(number), "number": number,
                "author": { "login": "me" }, "baseRefName": pr.base, "headRefName": pr.head,
                "headRefOid": head, "state": pr.state, "isDraft": pr.draft,
                "reviewDecision": pr.review,
                "mergeable": if clean { "MERGEABLE" } else { "CONFLICTING" },
                "headRepository": { "nameWithOwner": "acme/app" },
            }));
        }
        if args[0] != "merge" {
            return Err(OLD_GH.replace("COMMAND", &args[0]));
        }
        github.writes.push(format!("merge {number}"));
        let base_sha = sh(&self.bare, &["rev-parse", &base]);
        if github.failing_merges > 0 {
            github.failing_merges -= 1;
            return Err("HTTP 502: Bad gateway".into());
        }
        if github.own_queue {
            github.in_queue.insert(number, "AWAITING_CHECKS");
            return Ok(json!({}));
        }
        if github.strict && self.behind(&pr) {
            return Err("X Pull request is not mergeable".into());
        }
        let tree = self
            .merged_tree(&base_sha, &head)
            .ok_or("X Pull request is not mergeable")?;
        assert!(
            args.contains(&head),
            "merges pin the commit they were checked at"
        );
        // Its own message, or a commit made in the same second is the same one.
        let message = format!("Change {number} (#{number})");
        let squashed = sh(
            &self.bare,
            &["commit-tree", &tree, "-p", &base_sha, "-m", &message],
        );
        sh(&self.bare, &["update-ref", &base, &squashed]);
        github.prs[ix].state = "MERGED";
        if let Some(base) = github.merges_into {
            github.prs[ix].base = base.into();
        }
        github.prs[ix].kept = Some(head);
        Ok(json!({}))
    }

    /// Merge the base into a pull request's branch, as GitHub does.
    fn update_branch(
        &self,
        github: &mut Github,
        pr: &Pr,
        expected: Option<&str>,
    ) -> Result<Value, String> {
        let head = self.head(pr);
        if expected != Some(head.as_str()) {
            return Err(
                "gh: expected head sha didn\u{2019}t match current head ref. (HTTP 422)".into(),
            );
        }
        let base = sh(
            &self.bare,
            &["rev-parse", &format!("refs/heads/{}", pr.base)],
        );
        let tree = self
            .merged_tree(&base, &head)
            .ok_or("gh: merge conflict between base and head (HTTP 422)")?;
        let message = format!("Change {}", pr.number);
        let updated = sh(
            &self.bare,
            &[
                "commit-tree",
                &tree,
                "-p",
                &base,
                "-p",
                &head,
                "-m",
                &message,
            ],
        );
        sh(
            &self.bare,
            &["update-ref", &format!("refs/heads/{}", pr.head), &updated],
        );
        if let Some(state) = github.fresh {
            github.checks.insert(updated, state);
        }
        Ok(json!({ "message": "Updating pull request branch." }))
    }
}

#[async_trait::async_trait]
impl ProcessRunner for FakeGithub {
    async fn run(&self, request: ProcessRequest) -> Result<ProcessOutput, ProcessRunError> {
        assert_eq!(request.program, "gh");
        let mut github = self.state.lock().unwrap();
        for pr in &github.prs {
            let name = format!("refs/pull/{}/head", pr.number);
            sh(&self.bare, &["update-ref", &name, &self.head(pr)]);
        }
        let body = request
            .stdin
            .as_deref()
            .map(|stdin| serde_json::from_slice(stdin).unwrap())
            .unwrap_or_default();
        let merging = request.args[..2] == ["pr", "merge"];
        let result = match request.args[0].as_str() {
            "api" => self.api(&mut github, &request.args[1..], body),
            "pr" => self.pr(&mut github, &request.args[1..]),
            _ => Err("unexpected command".into()),
        };
        if merging && std::mem::take(&mut github.lose_merge_receipt) {
            return Err(ProcessRunError::Timeout);
        }
        let (success, stdout, stderr) = match result {
            Ok(value) => (true, value.to_string(), String::new()),
            Err(error) => (false, json!({ "message": error }).to_string(), error),
        };
        Ok(ProcessOutput {
            success,
            stdout: stdout.into_bytes(),
            stderr: stderr.into_bytes(),
            stdout_truncated: false,
        })
    }
}

#[derive(Clone, Default)]
struct FakeHost {
    root: PathBuf,
    chats: Arc<Mutex<Vec<ChatCheckout>>>,
    busy: Arc<Mutex<Vec<String>>>,
    /// Chats whose agent stopped with messages still waiting.
    paused: Arc<Mutex<Vec<String>>>,
    sent: Arc<Mutex<Vec<(String, String)>>>,
    followed: Arc<Mutex<Vec<(String, String)>>>,
}

#[async_trait::async_trait]
impl Host for FakeHost {
    fn roots(&self, _: Option<&str>) -> Vec<PathBuf> {
        vec![self.root.clone()]
    }
    fn chats(&self) -> Vec<ChatCheckout> {
        self.chats.lock().unwrap().clone()
    }
    fn busy(&self, chat: &str) -> bool {
        self.working(chat) || self.paused.lock().unwrap().iter().any(|id| id == chat)
    }
    fn working(&self, chat: &str) -> bool {
        self.busy.lock().unwrap().iter().any(|id| id == chat)
    }
    async fn send(&self, chat: &ChatCheckout, prompt: &str) -> Result<bool, EngineError> {
        self.sent
            .lock()
            .unwrap()
            .push((chat.id.clone(), prompt.to_owned()));
        Ok(true)
    }
    fn project(&self, _: Option<&str>, _: &Path) -> Result<String, EngineError> {
        Ok("project".into())
    }
    async fn create_worktree(&self, root: &Path, base: &str) -> Result<Worktree, EngineError> {
        let path = root.with_file_name("on-top");
        sh(root, &["fetch", "--quiet", "origin"]);
        sh(
            root,
            &[
                "worktree",
                "add",
                "-b",
                "zuse/on-top",
                path.to_str().unwrap(),
                base,
            ],
        );
        Ok(Worktree {
            repo_path: root.to_string_lossy().into(),
            path: path.to_string_lossy().into(),
            branch: "zuse/on-top".into(),
            name: "on-top".into(),
            checkout_id: None,
        })
    }
    async fn name_branch(&self, worktree: &Worktree, _: &str) -> Result<String, EngineError> {
        Ok(worktree.branch.clone())
    }
    async fn delete_worktree(&self, _: &Path, _: &Worktree) {}
    fn start_chat(
        &self,
        _: Option<&str>,
        _: &str,
        worktree: &Worktree,
        branch: &str,
        title: &str,
    ) -> Result<String, EngineError> {
        self.chats.lock().unwrap().push(ChatCheckout {
            id: "new".into(),
            title: title.into(),
            cwd: std::fs::canonicalize(&worktree.path).unwrap(),
            branch: branch.into(),
        });
        Ok("new".into())
    }
    async fn follow(&self, chat: &str, _worktree: &Worktree, url: &str) {
        self.followed
            .lock()
            .unwrap()
            .push((chat.into(), url.into()));
    }
}

struct World {
    temp: tempfile::TempDir,
    github: Arc<FakeGithub>,
    host: FakeHost,
}

fn url(number: u64) -> String {
    format!("https://github.com/acme/app/pull/{number}")
}

fn write(dir: &Path, file: &str, text: &str) {
    std::fs::write(dir.join(file), text).unwrap();
    sh(dir, &["add", file]);
}

impl World {
    /// A repository whose `main` has `shared.txt`, cloned with a remote that
    /// reads as GitHub's.
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let bare = temp.path().join("remote.git");
        let clone = temp.path().join("app");
        sh(
            temp.path(),
            &["init", "--quiet", "--bare", "-b", "main", "remote.git"],
        );
        sh(temp.path(), &["init", "--quiet", "-b", "main", "app"]);
        for (key, value) in [
            ("user.name", "Test"),
            ("user.email", "test@example.com"),
            ("commit.gpgSign", "false"),
            ("remote.origin.url", "https://github.com/acme/app.git"),
            ("remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*"),
        ] {
            sh(&clone, &["config", key, value]);
        }
        let rewrite = format!("url.{}.insteadOf", bare.display());
        sh(
            &clone,
            &["config", &rewrite, "https://github.com/acme/app.git"],
        );
        write(&clone, "shared.txt", "one\n");
        sh(&clone, &["commit", "--quiet", "-m", "Start"]);
        sh(&clone, &["push", "--quiet", "origin", "main"]);
        sh(&bare, &["config", "user.name", "Test"]);
        sh(&bare, &["config", "user.email", "test@example.com"]);
        Self {
            github: Arc::new(FakeGithub {
                bare,
                state: Default::default(),
            }),
            host: FakeHost {
                root: clone,
                ..Default::default()
            },
            temp,
        }
    }

    /// Open the engine's state as a fresh start would.
    fn work(&self) -> PullRequestWork {
        PullRequestWork::with_host(
            self.temp.path(),
            GitHubCli::with_runner(self.github.clone()),
            Box::new(self.host.clone()),
        )
        .unwrap()
    }

    fn github(&self) -> MutexGuard<'_, Github> {
        self.github.state.lock().unwrap()
    }

    /// Open a pull request with one commit that writes `file`.
    fn open(&self, number: u64, base: &str, file: &str, text: &str) {
        let root = &self.host.root;
        let branch = format!("change-{number}");
        sh(root, &["checkout", "--quiet", "-b", &branch, base]);
        write(root, file, text);
        sh(
            root,
            &["commit", "--quiet", "-m", &format!("Change {number}")],
        );
        sh(root, &["push", "--quiet", "origin", &branch]);
        sh(root, &["checkout", "--quiet", "main"]);
        self.github().prs.push(Pr {
            number,
            head: branch,
            base: base.into(),
            state: "OPEN",
            draft: false,
            review: "",
            kept: None,
            fork: false,
        });
    }

    /// Three pull requests on top of each other.
    fn stack(&self) {
        self.open(1, "main", "a.txt", "a\n");
        self.open(2, "change-1", "b.txt", "b\n");
        self.open(3, "change-2", "c.txt", "c\n");
    }

    /// Someone pushes to a branch from another computer.
    fn push_elsewhere(&self, branch: &str, file: &str, text: &str) {
        let other = self.temp.path().join("other");
        if other.exists() {
            std::fs::remove_dir_all(&other).unwrap();
        }
        sh(
            self.temp.path(),
            &["clone", "--quiet", "-b", branch, "remote.git", "other"],
        );
        write(&other, file, text);
        sh(&other, &["commit", "--quiet", "-m", "Pushed elsewhere"]);
        sh(&other, &["push", "--quiet", "origin", branch]);
    }

    /// A chat working on the second pull request, in its own worktree.
    fn second_chat(&self) -> PathBuf {
        let chat = self.temp.path().join("chat-2");
        sh(
            &self.host.root,
            &["worktree", "add", chat.to_str().unwrap(), "change-2"],
        );
        self.host.chats.lock().unwrap().push(ChatCheckout {
            id: "two".into(),
            title: "Second change".into(),
            cwd: std::fs::canonicalize(&chat).unwrap(),
            branch: "change-2".into(),
        });
        chat
    }

    fn head(&self, branch: &str) -> String {
        sh(
            &self.github.bare,
            &["rev-parse", &format!("refs/heads/{branch}")],
        )
    }

    fn on_main(&self, file: &str) -> String {
        sh(&self.github.bare, &["show", &format!("main:{file}")])
    }

    /// Subjects of the commits `branch` adds to `base`, newest first.
    fn commits(&self, base: &str, branch: &str) -> Vec<String> {
        sh(
            &self.github.bare,
            &["log", "--format=%s", &format!("{base}..{branch}")],
        )
        .lines()
        .map(str::to_owned)
        .collect()
    }

    fn base_of(&self, number: u64) -> String {
        let github = self.github();
        let pr = github.prs.iter().find(|p| p.number == number).unwrap();
        pr.base.clone()
    }

    fn change(&self, number: u64, change: impl FnOnce(&mut Pr)) {
        change(
            self.github()
                .prs
                .iter_mut()
                .find(|p| p.number == number)
                .unwrap(),
        );
    }

    fn checks(&self, number: u64, state: &'static str) {
        let head = self.head(&format!("change-{number}"));
        self.github().checks.insert(head, state);
    }

    fn merges(&self) -> Vec<String> {
        let github = self.github();
        github
            .writes
            .iter()
            .filter(|w| w.starts_with("merge "))
            .cloned()
            .collect()
    }
}

async fn queue(work: &PullRequestWork, number: u64) -> Result<(), EngineError> {
    work.enqueue(MergeQueueRequest {
        url: url(number),
        chat_id: None,
        method: Method::Squash,
    })
    .await
    .map(|_| ())
}

/// One pass over the queue, as if every wait had elapsed.
async fn pass(work: &PullRequestWork) {
    // Half a minute goes by.
    work.change(|state| {
        for entry in &mut state.queue {
            entry.head_since -= 30_000;
        }
    })
    .unwrap();
    pass_at_once(work).await;
}

async fn pass_at_once(work: &PullRequestWork) {
    work.advance_queues(&mut Schedule::default()).await;
}

async fn settle(work: &PullRequestWork) {
    for _ in 0..12 {
        pass(work).await;
    }
}

fn needs_restack(stack: &zuse_protocol::pull_request_flows::PullRequestStack) -> bool {
    stack.entries.iter().any(|pr| pr.needs_restack.is_some())
}

fn shown(work: &PullRequestWork, number: u64) -> (State, Option<usize>, Option<String>) {
    let flows = work.subscribe().borrow().clone();
    let entry = flows.queued(&url(number)).expect("in the queue");
    (entry.state, entry.position, entry.reason.clone())
}

#[tokio::test]
async fn one_that_is_only_behind_merges_as_it_is() {
    let world = World::new();
    world.open(1, "main", "a.txt", "a\n");
    world.open(2, "main", "b.txt", "b\n");
    let before = world.head("change-2");
    let work = world.work();
    queue(&work, 1).await.unwrap();
    queue(&work, 2).await.unwrap();
    settle(&work).await;
    assert_eq!(shown(&work, 2).0, State::Merged);
    assert_eq!(world.github().writes, ["merge 1", "merge 2"]);
    assert_eq!(world.head("change-2"), before);
    assert_eq!(
        (world.on_main("a.txt"), world.on_main("b.txt")),
        ("a".into(), "b".into())
    );
}

#[tokio::test]
async fn a_repository_that_requires_the_latest_base_gets_it_retested() {
    let world = World::new();
    world.open(1, "main", "a.txt", "a\n");
    world.open(2, "main", "b.txt", "b\n");
    world.github().strict = true;
    world.github().fresh = Some("PENDING");
    let work = world.work();
    queue(&work, 1).await.unwrap();
    queue(&work, 2).await.unwrap();
    assert_eq!(shown(&work, 1), (State::Queued, Some(1), None));
    assert_eq!(shown(&work, 2), (State::Queued, Some(2), None));

    pass(&work).await;
    assert_eq!(shown(&work, 1).0, State::Merged);
    assert_eq!(shown(&work, 2), (State::Queued, Some(1), None));

    // The second one was tested without the first, so it isn't merged yet.
    pass(&work).await;
    assert_eq!(shown(&work, 2).0, State::Updating);
    settle(&work).await;
    assert_eq!(shown(&work, 2).0, State::WaitingForChecks);
    assert_eq!(world.merges(), ["merge 1"]);

    world.checks(2, "SUCCESS");
    settle(&work).await;
    assert_eq!(shown(&work, 2).0, State::Merged);
    assert_eq!(world.merges(), ["merge 1", "merge 2"]);
}

#[tokio::test]
async fn a_failing_check_removes_only_that_pull_request() {
    let world = World::new();
    world.open(1, "main", "a.txt", "a\n");
    world.open(2, "main", "b.txt", "b\n");
    world.checks(1, "PENDING");
    let work = world.work();
    queue(&work, 1).await.unwrap();
    queue(&work, 2).await.unwrap();
    settle(&work).await;
    assert_eq!(shown(&work, 1).0, State::WaitingForChecks);
    assert_eq!(shown(&work, 2).0, State::Queued, "the first one goes first");

    world.checks(1, "FAILURE");
    settle(&work).await;
    assert_eq!(
        shown(&work, 1),
        (State::Removed, None, Some("Check build failed".into()))
    );
    assert_eq!(shown(&work, 2).0, State::Merged);

    // Fixed and queued again, it replaces its removed entry.
    world.checks(1, "SUCCESS");
    queue(&work, 1).await.unwrap();
    settle(&work).await;
    assert_eq!(shown(&work, 1).0, State::Merged);
}

#[tokio::test]
async fn a_conflict_with_the_new_base_removes_it_with_the_reason() {
    let world = World::new();
    world.open(1, "main", "shared.txt", "first\n");
    world.open(2, "main", "shared.txt", "second\n");
    let work = world.work();
    queue(&work, 1).await.unwrap();
    queue(&work, 2).await.unwrap();
    settle(&work).await;
    assert_eq!(shown(&work, 1).0, State::Merged);
    assert_eq!(
        shown(&work, 2),
        (State::Removed, None, Some("Conflicts with main".into()))
    );
    assert_eq!(world.merges(), ["merge 1"]);
}

#[tokio::test]
async fn removing_an_entry_moves_the_rest_up_and_clearing_forgets_it() {
    let world = World::new();
    for (number, file) in [(1, "a.txt"), (2, "b.txt"), (3, "c.txt")] {
        world.open(number, "main", file, "x\n");
        world.checks(number, "PENDING");
    }
    let work = world.work();
    for number in 1..=3 {
        queue(&work, number).await.unwrap();
    }
    pass(&work).await;
    work.dequeue(&url(2)).await.unwrap();
    assert_eq!(shown(&work, 3).1, Some(2));
    world.checks(1, "FAILURE");
    pass(&work).await;
    assert_eq!(shown(&work, 1).0, State::Removed);
    work.dequeue(&url(1)).await.unwrap();
    assert_eq!(work.subscribe().borrow().queue.len(), 1);
}

#[tokio::test]
async fn a_restart_mid_merge_never_merges_twice() {
    let world = World::new();
    world.open(1, "main", "a.txt", "a\n");
    world.open(2, "main", "b.txt", "b\n");
    world.github().lose_merge_receipt = true;
    {
        let work = world.work();
        queue(&work, 1).await.unwrap();
        queue(&work, 2).await.unwrap();
        // Stop right after the request was saved and sent.
        let entry = work.store().state.queue[0].clone();
        work.change(|state| {
            state.queue[0].merging = Some((entry.head.clone(), crate::now_ms()));
            state.queue[0].view.state = State::Merging;
        })
        .unwrap();
        let sent = work
            .inner
            .github
            .flow_merge(&url(1), Method::Squash, &entry.head)
            .await;
        assert!(sent.is_err(), "the receipt was lost");
    }
    let work = world.work();
    assert_eq!(shown(&work, 1).0, State::Merging);
    settle(&work).await;
    assert_eq!(shown(&work, 1).0, State::Merged);
    assert_eq!(shown(&work, 2).0, State::Merged);
    assert_eq!(world.merges(), ["merge 1", "merge 2"]);
}

#[tokio::test]
async fn changes_made_by_someone_else_are_noticed() {
    let world = World::new();
    for (number, file) in [(1, "a.txt"), (2, "b.txt"), (3, "c.txt")] {
        world.open(number, "main", file, "x\n");
        world.checks(number, "PENDING");
    }
    let work = world.work();
    for number in 1..=3 {
        queue(&work, number).await.unwrap();
    }
    let kept = world.head("change-2");
    world.change(1, |pr| pr.state = "CLOSED");
    world.change(2, |pr| {
        pr.state = "MERGED";
        pr.kept = Some(kept);
    });
    world.change(3, |pr| pr.draft = true);
    settle(&work).await;
    assert_eq!(shown(&work, 1).2.as_deref(), Some("Closed without merging"));
    assert_eq!(shown(&work, 2).0, State::Merged);
    assert_eq!(shown(&work, 3).2.as_deref(), Some("Changed to a draft"));
    assert!(world.merges().is_empty());
}

#[tokio::test]
async fn a_push_just_before_its_branch_is_updated_keeps_its_place() {
    let world = World::new();
    world.github().strict = true;
    world.open(1, "main", "a.txt", "a\n");
    world.open(2, "main", "b.txt", "b\n");
    let work = world.work();
    queue(&work, 1).await.unwrap();
    queue(&work, 2).await.unwrap();
    pass(&work).await;
    assert_eq!(shown(&work, 1).0, State::Merged);
    let bare = world.github.bare.clone();
    world.github().on_compare = Some(Box::new(move || {
        let tree = "refs/heads/change-2^{tree}";
        let parent = "refs/heads/change-2";
        let pushed = sh(&bare, &["commit-tree", tree, "-p", parent, "-m", "Pushed"]);
        sh(&bare, &["update-ref", parent, &pushed]);
    }));
    settle(&work).await;
    assert!(world.github().on_compare.is_none(), "it was compared");
    assert_eq!(shown(&work, 2).0, State::Merged);
}

#[tokio::test]
async fn waiting_for_a_review_does_not_hold_up_the_others() {
    let world = World::new();
    world.open(1, "main", "a.txt", "a\n");
    world.open(2, "main", "b.txt", "b\n");
    world.change(1, |pr| pr.review = "REVIEW_REQUIRED");
    let work = world.work();
    queue(&work, 1).await.unwrap();
    queue(&work, 2).await.unwrap();
    settle(&work).await;
    assert_eq!(shown(&work, 1).0, State::WaitingForReview);
    assert_eq!(shown(&work, 2).0, State::Merged);
    world.change(1, |pr| pr.review = "APPROVED");
    settle(&work).await;
    assert_eq!(shown(&work, 1).0, State::Merged);
}

#[tokio::test]
async fn githubs_own_queue_is_used_where_the_repository_has_one() {
    let world = World::new();
    world.open(1, "main", "a.txt", "a\n");
    world.open(2, "main", "b.txt", "b\n");
    world.github().own_queue = true;
    let work = world.work();
    assert_eq!(
        work.stack(&url(1)).await.unwrap().merge_service,
        MergeService::Github
    );
    queue(&work, 1).await.unwrap();
    queue(&work, 2).await.unwrap();
    settle(&work).await;
    // Both are GitHub's to order; it reports its own place.
    assert_eq!(shown(&work, 1), (State::WaitingForChecks, Some(4), None));
    assert_eq!(shown(&work, 2).0, State::WaitingForChecks);
    assert_eq!(world.merges(), ["merge 1", "merge 2"], "each is sent once");

    work.dequeue(&url(2)).await.unwrap();
    assert!(world.github().writes.contains(&"dequeue 2".to_owned()));
    world.github().in_queue.clear();
    settle(&work).await;
    assert_eq!(
        shown(&work, 1).2.as_deref(),
        Some("GitHub took it out of its merge queue")
    );
}

#[tokio::test]
async fn a_change_below_needs_a_restack_that_keeps_each_ones_own_commits() {
    let world = World::new();
    world.stack();
    let work = world.work();
    let stack = work.stack(&url(2)).await.unwrap();
    assert_eq!(
        stack.entries.iter().map(|p| p.number).collect::<Vec<_>>(),
        [3, 2, 1]
    );
    assert_eq!(stack.base, "main");
    assert!(!needs_restack(&stack));
    assert!(work.restack(request(2)).await.is_err(), "nothing to do");

    // The bottom one is rewritten, not just extended.
    let root = &world.host.root;
    sh(root, &["checkout", "--quiet", "change-1"]);
    write(root, "a.txt", "a, reviewed\n");
    sh(
        root,
        &["commit", "--quiet", "--amend", "-m", "Change 1 again"],
    );
    sh(root, &["push", "--quiet", "--force", "origin", "change-1"]);
    sh(root, &["checkout", "--quiet", "main"]);
    // One of them is checked out in its own chat's worktree.
    let chat = world.temp.path().join("chat-3");
    sh(
        root,
        &["worktree", "add", chat.to_str().unwrap(), "change-3"],
    );

    let stack = work.stack(&url(2)).await.unwrap();
    assert_eq!(stack.entries[0].needs_restack, None);
    assert_eq!(
        stack.entries[1].needs_restack.as_deref(),
        Some("#1 below it changed")
    );
    restacked(&work, 2).await;
    assert_eq!(
        world.commits("main", "change-3"),
        ["Change 3", "Change 2", "Change 1 again"]
    );
    assert_eq!(sh(&chat, &["rev-parse", "HEAD"]), world.head("change-3"));
    assert_eq!(sh(&chat, &["status", "--porcelain"]), "");
    assert!(!needs_restack(&work.stack(&url(2)).await.unwrap()));
    let restack = work.subscribe().borrow().restacks[0].clone();
    assert_eq!(restack.state, RestackState::Done);
    assert_eq!(
        restack.items.iter().map(|i| i.number).collect::<Vec<_>>(),
        [2, 3]
    );
    assert_eq!(
        sh(root, &["for-each-ref", "refs/zuse"]),
        "",
        "nothing is left behind"
    );
}

fn request(number: u64) -> PullRequestRequest {
    PullRequestRequest {
        url: url(number),
        chat_id: None,
    }
}

async fn restacked(work: &PullRequestWork, number: u64) {
    let mut updates = work.subscribe();
    let restack = work.restack(request(number)).await.unwrap();
    updates
        .wait_for(|flows| {
            flows
                .restacks
                .iter()
                .any(|r| r.id == restack.id && r.state != RestackState::Running)
        })
        .await
        .unwrap();
}

/// Squash-merge the bottom pull request outside the queue.
async fn merge_bottom(world: &World, work: &PullRequestWork) {
    let head = world.head("change-1");
    work.inner
        .github
        .flow_merge(&url(1), Method::Squash, &head)
        .await
        .unwrap();
}

#[tokio::test]
async fn after_the_bottom_one_merges_the_rest_move_onto_the_trunk() {
    let world = World::new();
    // The second one edits what the first one added: merging main in would
    // conflict with the squashed copy.
    world.open(1, "main", "a.txt", "a\n");
    world.open(2, "change-1", "a.txt", "a, then more\n");
    world.open(3, "change-2", "c.txt", "c\n");
    let work = world.work();
    work.stack(&url(2)).await.unwrap();
    merge_bottom(&world, &work).await;
    let stack = work.stack(&url(3)).await.unwrap();
    assert_eq!(stack.base, "main");
    assert_eq!(
        stack.entries[1].needs_restack.as_deref(),
        Some("#1 below it merged")
    );
    restacked(&work, 3).await;
    assert_eq!(world.base_of(2), "main");
    assert_eq!(world.base_of(3), "change-2");
    assert_eq!(world.commits("main", "change-3"), ["Change 3", "Change 2"]);
}

#[tokio::test]
async fn reading_a_stack_again_tells_clients_nothing_new() {
    let world = World::new();
    world.open(1, "main", "a.txt", "a\n");
    world.open(2, "change-1", "b.txt", "b\n");
    world.open(3, "change-2", "c.txt", "c\n");
    let work = world.work();
    let mut updates = work.subscribe();
    updates.borrow_and_update();
    for _ in 0..2 {
        assert_eq!(work.stack(&url(3)).await.unwrap().entries.len(), 3);
    }
    let known = work.store().state.links.clone();
    work.stack(&url(3)).await.unwrap();
    assert_eq!(work.store().state.links, known);
    assert!(!updates.has_changed().unwrap());
}

#[tokio::test]
async fn a_restack_is_still_needed_after_github_moved_the_base_itself() {
    let world = World::new();
    world.stack();
    let work = world.work();
    work.stack(&url(2)).await.unwrap();
    merge_bottom(&world, &work).await;
    world.change(2, |pr| pr.base = "main".into());
    let stack = work.stack(&url(2)).await.unwrap();
    assert_eq!(
        stack.entries[1].needs_restack.as_deref(),
        Some("#1 below it merged")
    );
    restacked(&work, 2).await;
    assert_eq!(world.commits("main", "change-2"), ["Change 2"]);
    assert!(!needs_restack(&work.stack(&url(2)).await.unwrap()));
}

#[tokio::test]
async fn a_long_lived_base_is_not_mistaken_for_a_merged_pull_request() {
    let world = World::new();
    let root = &world.host.root;
    sh(root, &["branch", "develop", "main"]);
    sh(root, &["push", "--quiet", "origin", "develop"]);
    world.open(4, "develop", "d.txt", "d\n");
    let develop = world.head("develop");
    for (number, head, base) in [(2, "old-work", "develop"), (3, "develop", "main")] {
        world.github().prs.push(Pr {
            number,
            head: head.into(),
            base: base.into(),
            state: "MERGED",
            draft: false,
            review: "",
            kept: Some(develop.clone()),
            fork: false,
        });
    }
    let stack = world.work().stack(&url(4)).await.unwrap();
    assert_eq!(stack.base, "develop");
    assert!(!needs_restack(&stack));
}

#[tokio::test]
async fn a_conflict_stops_the_restack_and_goes_to_that_ones_chat() {
    let world = World::new();
    world.open(1, "main", "a.txt", "a\n");
    world.open(2, "change-1", "shared.txt", "from two\n");
    world.open(3, "change-2", "c.txt", "c\n");
    world.push_elsewhere("change-1", "shared.txt", "from one\n");
    let chat = world.second_chat();
    let before = (world.head("change-2"), world.head("change-3"));
    let work = world.work();
    restacked(&work, 1).await;
    let restack = work.subscribe().borrow().restacks[0].clone();
    assert_eq!(restack.state, RestackState::Conflict);
    assert_eq!(
        restack.message.as_deref(),
        Some("#2 conflicts with #1 in shared.txt. “Second change” is resolving it.")
    );
    assert_eq!(restack.chat_id.as_deref(), Some("two"));
    assert_eq!(
        restack.items.iter().map(|i| i.step).collect::<Vec<_>>(),
        [RestackStep::Conflict, RestackStep::Skipped]
    );
    assert_eq!(
        (world.head("change-2"), world.head("change-3")),
        before,
        "neither branch moved"
    );
    assert_eq!(sh(&chat, &["status", "--porcelain"]), "");
    let sent = world.host.sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].1.contains("git rebase --onto"), "{}", sent[0].1);
}

#[tokio::test]
async fn work_that_is_not_pushed_stops_a_restack_before_anything_moves() {
    let world = World::new();
    world.stack();
    world.push_elsewhere("change-1", "a.txt", "more\n");
    let chat = world.temp.path().join("chat-3");
    sh(
        &world.host.root,
        &["worktree", "add", chat.to_str().unwrap(), "change-3"],
    );
    std::fs::write(chat.join("c.txt"), "not committed\n").unwrap();
    let before = world.head("change-2");
    let work = world.work();
    restacked(&work, 1).await;
    let restack = work.subscribe().borrow().restacks[0].clone();
    assert_eq!(restack.state, RestackState::Failed);
    assert!(restack.message.unwrap().starts_with("#3 has changes"));
    assert_eq!(world.head("change-2"), before);
    assert_eq!(
        std::fs::read_to_string(chat.join("c.txt")).unwrap(),
        "not committed\n"
    );
}

#[tokio::test]
async fn an_interrupted_restack_continues_from_where_it_stopped() {
    let world = World::new();
    world.stack();
    world.push_elsewhere("change-1", "a.txt", "more\n");
    {
        let work = world.work();
        let stack = work.stack(&url(1)).await.unwrap();
        let checkout: Repository = work.checkout("acme/app", None).await.unwrap();
        // The restack was saved and its first push went through.
        work.change(|state| {
            state.restacks.push(store::Restacking {
                view: zuse_protocol::pull_request_flows::Restack {
                    id: "restack".into(),
                    repository: "acme/app".into(),
                    items: [2, 3]
                        .map(|number| zuse_protocol::pull_request_flows::RestackItem {
                            number,
                            url: url(number),
                            step: Default::default(),
                        })
                        .to_vec(),
                    ..Default::default()
                },
                url: url(1),
                chat_id: None,
                onto: None,
            })
        })
        .unwrap();
        let second = &stack.entries[1];
        let below = work
            .below("acme/app", second, &stack.entries)
            .await
            .unwrap();
        work.place(&checkout, "acme/app", second, &below, false)
            .await
            .unwrap();
    }
    let work = world.work();
    assert_eq!(
        work.subscribe().borrow().restacks[0].state,
        RestackState::Running
    );
    work.resume_restacks().await;
    assert_eq!(
        work.subscribe().borrow().restacks[0].state,
        RestackState::Done
    );
    assert_eq!(
        world.commits("main", "change-3"),
        ["Change 3", "Change 2", "Pushed elsewhere", "Change 1"]
    );
}

async fn merge_stack(work: &PullRequestWork, number: u64) -> Result<usize, EngineError> {
    work.merge_stack(MergeQueueRequest {
        url: url(number),
        chat_id: None,
        method: Method::Squash,
    })
    .await
    .map(|entries| entries.len())
}

#[tokio::test]
async fn a_stack_merges_from_the_bottom_up() {
    let world = World::new();
    world.open(1, "main", "a.txt", "a\n");
    world.open(2, "change-1", "a.txt", "a, then more\n");
    world.open(3, "change-2", "a.txt", "a, then more, then done\n");
    let work = world.work();
    assert!(queue(&work, 2).await.is_err(), "it would merge into #1");
    assert_eq!(merge_stack(&work, 2).await.unwrap(), 3);
    assert_eq!(shown(&work, 3).1, Some(3));
    settle(&work).await;
    for number in 1..=3 {
        assert_eq!(shown(&work, number), (State::Merged, None, None));
    }
    assert_eq!(world.merges(), ["merge 1", "merge 2", "merge 3"]);
    assert_eq!(
        sh(&world.github.bare, &["log", "--format=%s", "main"])
            .lines()
            .collect::<Vec<_>>(),
        ["Change 3 (#3)", "Change 2 (#2)", "Change 1 (#1)", "Start"]
    );
}

#[tokio::test]
async fn a_stack_stops_at_the_first_that_cannot_merge() {
    let world = World::new();
    world.stack();
    let work = world.work();
    merge_stack(&work, 1).await.unwrap();
    pass(&work).await;
    assert_eq!(shown(&work, 1).0, State::Merged);
    // The next one is rebased onto the trunk, and its checks fail there.
    pass(&work).await;
    assert_eq!(shown(&work, 2).0, State::Updating);
    world.checks(2, "FAILURE");
    settle(&work).await;
    assert_eq!(shown(&work, 2).2.as_deref(), Some("Check build failed"));
    assert_eq!(
        shown(&work, 3).2.as_deref(),
        Some("#2 below it didn't merge into main")
    );
    assert_eq!(world.merges(), ["merge 1"]);
}

#[tokio::test]
async fn a_pull_request_on_top_gets_its_own_branch_and_chat() {
    let world = World::new();
    world.open(1, "main", "a.txt", "a\n");
    let work = world.work();
    let started = work
        .start_on_top(StartStackedPullRequest {
            url: url(1),
            chat_id: None,
            title: "The next step".into(),
        })
        .await
        .unwrap();
    assert_eq!(started.url.as_deref(), Some(url(2).as_str()));
    assert_eq!(started.chat_id, "new");
    assert_eq!(
        *world.host.followed.lock().unwrap(),
        [("new".to_owned(), url(2))]
    );
    assert_eq!(world.base_of(2), "change-1");
    assert!(world.github().prs[1].draft);
    assert_eq!(
        world.commits("change-1", &started.branch),
        ["The next step"]
    );
    assert_eq!(world.github().stacks, [vec![1, 2]]);
    let stack = work.stack(&url(2)).await.unwrap();
    assert_eq!(stack.entries.len(), 2);
    assert!(!needs_restack(&stack));
}

/// The wait after an unanswered merge request is over.
fn wait_out_the_merge(work: &PullRequestWork) {
    work.change(|state| {
        for entry in &mut state.queue {
            if let Some((_, at)) = &mut entry.merging {
                *at = 0;
            }
        }
    })
    .unwrap();
}

#[tokio::test]
async fn a_merge_request_that_fails_is_sent_again() {
    let world = World::new();
    world.open(1, "main", "a.txt", "a\n");
    world.github().failing_merges = 1;
    let work = world.work();
    queue(&work, 1).await.unwrap();
    settle(&work).await;
    let (state, _, reason) = shown(&work, 1);
    assert_eq!(state, State::Merging);
    assert!(reason.unwrap().ends_with("Trying again."));
    assert_eq!(world.merges(), ["merge 1"]);
    wait_out_the_merge(&work);
    settle(&work).await;
    assert_eq!(shown(&work, 1), (State::Merged, None, None));
    assert_eq!(world.merges(), ["merge 1", "merge 1"]);
}

#[tokio::test]
async fn a_merge_that_never_goes_through_is_given_up_with_the_reason() {
    let world = World::new();
    world.open(1, "main", "a.txt", "a\n");
    world.github().failing_merges = usize::MAX;
    let work = world.work();
    queue(&work, 1).await.unwrap();
    for _ in 0..10 {
        settle(&work).await;
        wait_out_the_merge(&work);
    }
    assert_eq!(
        shown(&work, 1),
        (
            State::Removed,
            None,
            Some("GitHub didn't confirm the merge after 5 tries".into())
        )
    );
    assert_eq!(world.merges().len(), 5);
}

#[tokio::test]
async fn checks_github_does_not_report_are_waited_for() {
    let world = World::new();
    world.open(1, "main", "a.txt", "a\n");
    world.checks(1, "UNKNOWN");
    let work = world.work();
    queue(&work, 1).await.unwrap();
    // Long enough for a pull request without checks to merge.
    work.change(|state| state.queue[0].head_since = 0).unwrap();
    settle(&work).await;
    assert_eq!(shown(&work, 1).0, State::WaitingForChecks);
    assert!(world.merges().is_empty());
    work.change(|state| state.queue[0].unknown_since = Some(0))
        .unwrap();
    settle(&work).await;
    assert_eq!(
        shown(&work, 1).2.as_deref(),
        Some("GitHub didn't report its checks")
    );
    assert!(world.merges().is_empty());
}

#[tokio::test]
async fn a_second_change_to_the_trunk_moves_only_its_own_commits() {
    let world = World::new();
    world.open(1, "main", "a.txt", "a\n");
    world.open(2, "change-1", "b.txt", "b\n");
    let work = world.work();
    merge_stack(&work, 2).await.unwrap();
    pass(&work).await;
    pass(&work).await;
    assert_eq!(shown(&work, 2).0, State::Updating);
    world.checks(2, "PENDING");
    settle(&work).await;
    assert_eq!(shown(&work, 2).0, State::WaitingForChecks);
    // The same lines as the one that landed, which aren't this one's.
    world.push_elsewhere("main", "a.txt", "changed since\n");
    settle(&work).await;
    assert_eq!(shown(&work, 2), (State::Merged, None, None));
    assert_eq!(
        sh(&world.github.bare, &["show", "main:a.txt"]),
        "changed since"
    );
}

#[tokio::test]
async fn a_stack_with_a_draft_is_not_queued_at_all() {
    let world = World::new();
    world.stack();
    world.change(2, |pr| pr.draft = true);
    let work = world.work();
    let error = merge_stack(&work, 1).await.unwrap_err().to_string();
    assert!(error.contains("#2 is a draft"), "{error}");
    assert!(work.subscribe().borrow().queue.is_empty());
}

#[tokio::test]
async fn finished_entries_leave_by_themselves() {
    let world = World::new();
    world.open(1, "main", "a.txt", "a\n");
    world.open(2, "main", "b.txt", "b\n");
    world.open(3, "main", "c.txt", "c\n");
    world.checks(2, "FAILURE");
    world.checks(3, "PENDING");
    world.github().fresh = Some("PENDING");
    let work = world.work();
    for number in 1..=3 {
        queue(&work, number).await.unwrap();
    }
    settle(&work).await;
    let left = |hours: i64| {
        work.change(|state| state.expire(crate::now_ms() + hours * 60 * 60_000))
            .unwrap();
        let flows = work.subscribe().borrow().clone();
        flows.queue.iter().map(|e| e.number).collect::<Vec<_>>()
    };
    assert_eq!(left(0).len(), 3);
    assert_eq!(left(2), [3, 2], "why it was removed stays longer");
    assert_eq!(left(25), [3], "one that is waiting never expires");
}

#[tokio::test]
async fn an_open_release_does_not_make_its_branch_part_of_a_stack() {
    // One known by its name, one by what already merged into it.
    for branch in ["develop", "integration"] {
        let world = World::new();
        let root = &world.host.root;
        sh(root, &["branch", branch, "main"]);
        sh(root, &["push", "--quiet", "origin", branch]);
        world.open(4, branch, "d.txt", "d\n");
        world.open(5, "change-4", "e.txt", "e\n");
        let pr = |number, head: &str, base: &str, state| Pr {
            number,
            head: head.into(),
            base: base.into(),
            state,
            draft: false,
            review: "",
            kept: (state == "MERGED").then(|| world.head(branch)),
            fork: false,
        };
        let release = pr(3, branch, "main", "OPEN");
        world.github().prs.push(release);
        if branch == "integration" {
            let merged = pr(2, "old-work", branch, "MERGED");
            world.github().prs.push(merged);
        }
        world.push_elsewhere(branch, "other.txt", "other work\n");
        let work = world.work();
        let numbers = |stack: &zuse_protocol::pull_request_flows::PullRequestStack| {
            stack.entries.iter().map(|p| p.number).collect::<Vec<_>>()
        };
        let stack = work.stack(&url(4)).await.unwrap();
        assert_eq!(numbers(&stack), [5, 4], "{branch}");
        assert_eq!(stack.base, branch);
        assert!(!needs_restack(&stack), "{branch}");
        assert_eq!(numbers(&work.stack(&url(3)).await.unwrap()), [3]);
        assert_eq!(merge_stack(&work, 4).await.unwrap(), 2);
        settle(&work).await;
        assert_eq!(world.merges(), ["merge 4", "merge 5"], "{branch}");
    }
}

#[tokio::test]
async fn a_failure_after_the_push_leaves_the_checkout_where_github_is() {
    let world = World::new();
    world.stack();
    let root = &world.host.root;
    let chat = world.temp.path().join("chat-2");
    sh(
        root,
        &["worktree", "add", chat.to_str().unwrap(), "change-2"],
    );
    let work = world.work();
    work.stack(&url(2)).await.unwrap();
    merge_bottom(&world, &work).await;
    world.github().fixed_bases = true;
    let before = world.head("change-2");
    restacked(&work, 2).await;
    let state = || work.subscribe().borrow().restacks[0].state;
    assert_eq!(state(), RestackState::Failed);
    assert_ne!(world.head("change-2"), before, "it was pushed");
    assert_eq!(sh(&chat, &["rev-parse", "HEAD"]), world.head("change-2"));

    // The engine stopped before the checkout could follow, too.
    sh(&chat, &["reset", "--quiet", "--hard", &before]);
    work.change(|state| state.rewriting("acme/app", "change-2", &before))
        .unwrap();
    world.github().fixed_bases = false;
    restacked(&work, 2).await;
    assert_eq!(state(), RestackState::Done);
    assert_eq!(world.base_of(2), "main");
    assert_eq!(world.commits("main", "change-3"), ["Change 3", "Change 2"]);
    assert_eq!(sh(&chat, &["rev-parse", "HEAD"]), world.head("change-2"));
}

#[tokio::test]
async fn a_checkout_stopped_halfway_through_its_move_is_finished() {
    let world = World::new();
    world.stack();
    let chat = world.second_chat();
    let work = world.work();
    let before = world.head("change-2");
    // Rewritten and pushed; its files moved, its branch didn't.
    write(&chat, "b.txt", "rebased\n");
    sh(&chat, &["commit", "--quiet", "--amend", "-m", "Change 2"]);
    sh(&chat, &["push", "--quiet", "--force", "origin", "change-2"]);
    let pushed = world.head("change-2");
    sh(&chat, &["reset", "--quiet", "--hard", &before]);
    sh(&chat, &["read-tree", "-m", "-u", &before, &pushed]);
    let checkout = work.checkout("acme/app", None).await.unwrap();
    let staged = || sh(&chat, &["status", "--porcelain"]);
    assert_eq!(staged(), "M  b.txt");

    // Without a rewrite from here, what is staged is someone's work.
    let seen = checkout.check_owner("change-2", &pushed, &[]).await;
    assert!(seen.is_err());
    assert_eq!(sh(&chat, &["rev-parse", "HEAD"]), before);
    // So is anything else that is staged.
    let was = [before.clone()];
    write(&chat, "mine.txt", "mine\n");
    let seen = checkout.check_owner("change-2", &pushed, &was).await;
    assert!(seen.is_err());
    assert_eq!(sh(&chat, &["rev-parse", "HEAD"]), before);
    sh(&chat, &["rm", "--quiet", "--force", "mine.txt"]);

    let seen = checkout.check_owner("change-2", &pushed, &was).await;
    assert_eq!(seen.ok().flatten().as_deref(), Some(pushed.as_str()));
    assert_eq!(
        sh(&chat, &["rev-parse", "change-2", "HEAD"]),
        format!("{pushed}\n{pushed}")
    );
    assert_eq!(staged(), "");
}

#[tokio::test]
async fn one_on_the_trunk_stays_measured_from_there_when_its_queue_is_not_read() {
    for moved in [false, true] {
        let world = World::new();
        world.open(1, "main", "a.txt", "a\n");
        world.open(2, "change-1", "b.txt", "b\n");
        let _chat = world.second_chat();
        let work = world.work();
        merge_stack(&work, 2).await.unwrap();
        pass(&work).await;
        assert_eq!(shown(&work, 1).0, State::Merged);
        world.github().own_queue = true;
        world.github().failing_queue_reads = 1;
        pass(&work).await;
        assert_eq!(world.github().failing_queue_reads, 0);
        assert_eq!(world.base_of(2), "main");
        let trunk = world.head("main");
        assert_eq!(world.commits("main", "change-2"), ["Change 2"]);
        if moved {
            world.push_elsewhere("main", "b.txt", "from main\n");
        }
        settle(&work).await;
        if moved {
            let sent = world.host.sent.lock().unwrap().clone();
            let command = format!("git rebase --onto {} {trunk}`", world.head("main"));
            assert!(format!("{sent:?}").contains(&command), "{sent:?}");
        } else {
            // Asked again, GitHub says it has a queue of its own.
            let entry = work.subscribe().borrow().queue[0].clone();
            assert_eq!(entry.service, MergeService::Github);
            assert_eq!(entry.state, State::WaitingForChecks);
        }
    }
}

#[tokio::test]
async fn a_stack_with_a_branch_that_is_not_rebased_is_not_queued_at_all() {
    let world = World::new();
    world.open(1, "main", "a.txt", "a\n");
    world.open(2, "change-1", "b.txt", "b\n");
    let merged = Pr {
        number: 3,
        head: "old-work".into(),
        base: "change-2".into(),
        state: "MERGED",
        draft: false,
        review: "",
        kept: Some(world.head("change-2")),
        fork: false,
    };
    world.github().prs.push(merged);
    let work = world.work();
    assert_eq!(
        merge_stack(&work, 2).await.unwrap_err().to_string(),
        "Other work lands on change-2, so #2 can't be rebased."
    );
    settle(&work).await;
    assert!(work.subscribe().borrow().queue.is_empty());
    assert!(world.merges().is_empty());
}

#[tokio::test]
async fn a_request_githubs_queue_never_got_is_sent_again() {
    let world = World::new();
    world.open(1, "main", "a.txt", "a\n");
    world.github().own_queue = true;
    world.github().failing_merges = 1;
    let work = world.work();
    queue(&work, 1).await.unwrap();
    settle(&work).await;
    assert_eq!(world.merges(), ["merge 1"]);
    wait_out_the_merge(&work);
    settle(&work).await;
    assert_eq!(shown(&work, 1).0, State::WaitingForChecks);
    assert_eq!(world.merges(), ["merge 1", "merge 1"]);
}

/// Rewrite the bottom pull request elsewhere, so those above need a restack.
fn amend_bottom(world: &World) {
    world.push_elsewhere("change-1", "a.txt", "more\n");
}

fn restack_state(work: &PullRequestWork) -> (RestackState, Option<String>) {
    let restack = work.subscribe().borrow().restacks[0].clone();
    (restack.state, restack.message)
}

/// Where `number` belongs now, and the checkout to move it from.
async fn placing(
    work: &PullRequestWork,
    number: u64,
) -> (
    Repository,
    zuse_protocol::pull_request_flows::PullRequestStackEntry,
    stack::Below,
) {
    let stack = work.stack(&url(number)).await.unwrap();
    let pr = stack.entries.iter().find(|p| p.number == number).unwrap();
    let below = work.below("acme/app", pr, &stack.entries).await.unwrap();
    let checkout = work.checkout("acme/app", None).await.unwrap();
    (checkout, pr.clone(), below)
}

#[tokio::test]
async fn a_push_never_replaces_a_commit_it_has_not_seen() {
    let world = World::new();
    world.stack();
    let work = world.work();
    let checkout = work.checkout("acme/app", None).await.unwrap();
    let seen = world.head("change-2");
    world.push_elsewhere("change-2", "late.txt", "pushed meanwhile\n");
    let now = world.head("change-2");
    let refused = checkout
        .push("change-2", &seen, &world.head("change-1"))
        .await;
    assert!(matches!(refused, Err(git::Refused::Moved(_))));
    assert_eq!(world.head("change-2"), now);
}

#[tokio::test]
async fn a_restack_never_touches_the_branch_of_the_same_name_as_a_forks() {
    let world = World::new();
    world.open(1, "main", "a.txt", "a\n");
    world.open(2, "change-1", "b.txt", "b\n");
    let work = world.work();
    work.stack(&url(2)).await.unwrap();
    merge_bottom(&world, &work).await;
    world.change(2, |pr| pr.fork = true);
    let before = world.head("change-2");
    restacked(&work, 2).await;
    assert_eq!(
        restack_state(&work),
        (
            RestackState::Failed,
            Some("The branch of #2 isn't in acme/app.".into())
        )
    );
    assert_eq!(world.head("change-2"), before);
    assert_eq!(world.base_of(2), "change-1");
}

#[tokio::test]
async fn a_branch_other_work_lands_on_is_never_rewritten() {
    // One known by its name, one by what already merged into it.
    for branch in ["develop", "integration"] {
        let world = World::new();
        world.open(1, "main", "a.txt", "a\n");
        let root = &world.host.root;
        sh(root, &["branch", branch, "change-1"]);
        sh(root, &["push", "--quiet", "origin", branch]);
        world.push_elsewhere(branch, "own.txt", "own\n");
        let before = world.head(branch);
        let pr = |number, head: &str, base: &str, state| Pr {
            number,
            head: head.into(),
            base: base.into(),
            state,
            draft: false,
            review: "",
            kept: (state == "MERGED").then(|| before.clone()),
            fork: false,
        };
        let open = pr(2, branch, "change-1", "OPEN");
        world.github().prs.push(open);
        if branch == "integration" {
            let merged = pr(3, "old-work", branch, "MERGED");
            world.github().prs.push(merged);
        }
        amend_bottom(&world);
        let work = world.work();
        let (checkout, pr, below) = placing(&work, 2).await;
        let placed = work
            .place(&checkout, "acme/app", &pr, &below, false)
            .await
            .unwrap();
        assert!(matches!(placed, stack::Placed::Stopped(_)), "{branch}");
        assert_eq!(world.head(branch), before);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_commit_made_here_during_a_push_stays() {
    let world = World::new();
    world.stack();
    let root = &world.host.root;
    let chat = world.temp.path().join("chat-2");
    sh(
        root,
        &["worktree", "add", chat.to_str().unwrap(), "change-2"],
    );
    // Whoever works in the chat commits while GitHub takes the push.
    let hook = world.github.bare.join("hooks/post-receive");
    let commit = format!(
        "#!/bin/sh\ncd '{}' && env -u GIT_DIR git commit --quiet --allow-empty -m 'Made meanwhile'\n",
        chat.display()
    );
    amend_bottom(&world);
    std::fs::write(&hook, commit).unwrap();
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let work = world.work();
    restacked(&work, 1).await;
    assert_eq!(
        sh(&chat, &["log", "-1", "--format=%s"]),
        "Made meanwhile",
        "it is still on its branch"
    );
    let (state, message) = restack_state(&work);
    assert_eq!(state, RestackState::Failed);
    assert!(message.unwrap().contains("it has newer work"));
}

#[tokio::test]
async fn a_rebase_left_halfway_is_not_pulled_away() {
    let world = World::new();
    world.open(1, "main", "a.txt", "a\n");
    world.open(2, "change-1", "shared.txt", "from two\n");
    amend_bottom(&world);
    let root = &world.host.root;
    let chat = world.temp.path().join("chat-2");
    sh(
        root,
        &["worktree", "add", chat.to_str().unwrap(), "change-2"],
    );
    sh(root, &["checkout", "--quiet", "-b", "other", "main"]);
    write(root, "shared.txt", "from elsewhere\n");
    sh(root, &["commit", "--quiet", "-m", "Elsewhere"]);
    let stopped = Command::new("git")
        .args(["rebase", "other"])
        .current_dir(&chat)
        .output()
        .unwrap();
    assert!(!stopped.status.success(), "it stops at the conflict");
    let before = world.head("change-2");
    let work = world.work();
    restacked(&work, 2).await;
    assert_eq!(restack_state(&work).0, RestackState::Failed);
    assert_eq!(world.head("change-2"), before);
    assert_eq!(sh(root, &["rev-parse", "change-2"]), before);
}

#[tokio::test]
async fn a_pull_request_with_nothing_left_is_not_emptied() {
    let world = World::new();
    world.open(1, "main", "a.txt", "a\n");
    world.open(2, "change-1", "b.txt", "b\n");
    // Somebody already put the same change below it.
    world.push_elsewhere("change-1", "b.txt", "b\n");
    let before = world.head("change-2");
    let work = world.work();
    restacked(&work, 2).await;
    assert_eq!(
        restack_state(&work),
        (
            RestackState::Failed,
            Some("Everything in #2 is already in change-1.".into())
        )
    );
    assert_eq!(world.head("change-2"), before);
}

#[tokio::test]
async fn green_on_a_new_commit_is_not_trusted_at_once() {
    let world = World::new();
    world.open(1, "main", "a.txt", "a\n");
    let work = world.work();
    // Pushed a moment before: its first check passed before GitHub listed
    // the others.
    queue(&work, 1).await.unwrap();
    pass_at_once(&work).await;
    assert_eq!(shown(&work, 1).0, State::WaitingForChecks);
    // And pushed again once that one had waited long enough.
    work.change(|state| state.queue[0].head_since = 0).unwrap();
    world.push_elsewhere("change-1", "late.txt", "late\n");
    pass_at_once(&work).await;
    assert_eq!(shown(&work, 1).0, State::WaitingForChecks);
    assert!(world.merges().is_empty());
    settle(&work).await;
    assert_eq!(shown(&work, 1).0, State::Merged);
}

#[tokio::test]
async fn a_base_someone_chose_is_not_changed_back() {
    let world = World::new();
    world.stack();
    let root = &world.host.root;
    sh(root, &["branch", "elsewhere", "main"]);
    sh(root, &["push", "--quiet", "origin", "elsewhere"]);
    let work = world.work();
    merge_stack(&work, 1).await.unwrap();
    pass(&work).await;
    assert_eq!(shown(&work, 1).0, State::Merged);
    world.change(2, |pr| pr.base = "elsewhere".into());
    let before = world.head("change-2");
    settle(&work).await;
    assert_eq!(
        shown(&work, 2).2.as_deref(),
        Some("Base changed to elsewhere")
    );
    assert_eq!(world.base_of(2), "elsewhere");
    assert_eq!(world.head("change-2"), before);
}

#[tokio::test]
async fn one_merged_somewhere_else_does_not_take_the_rest_to_the_trunk() {
    let world = World::new();
    world.stack();
    world.checks(1, "PENDING");
    let work = world.work();
    merge_stack(&work, 1).await.unwrap();
    let kept = world.head("change-1");
    world.change(1, |pr| {
        pr.state = "MERGED";
        pr.base = "elsewhere".into();
        pr.kept = Some(kept);
    });
    let before = world.head("change-2");
    settle(&work).await;
    assert_eq!(shown(&work, 1).0, State::Merged);
    assert_eq!(
        shown(&work, 2).2.as_deref(),
        Some("#1 below it didn't merge into main")
    );
    assert_eq!(world.head("change-2"), before);
    assert!(world.merges().is_empty());
}

#[tokio::test]
async fn nothing_is_queued_while_its_branches_move() {
    let world = World::new();
    world.stack();
    let work = world.work();
    work.change(|state| {
        state.restacks.push(store::Restacking {
            view: zuse_protocol::pull_request_flows::Restack {
                id: "restack".into(),
                repository: "acme/app".into(),
                ..Default::default()
            },
            url: url(1),
            chat_id: None,
            onto: None,
        })
    })
    .unwrap();
    assert!(queue(&work, 1).await.is_err());
    assert!(merge_stack(&work, 1).await.is_err());
    assert!(work.subscribe().borrow().queue.is_empty());
}

#[tokio::test]
async fn stopping_a_merge_takes_out_everything_above_too() {
    let world = World::new();
    world.stack();
    let work = world.work();
    merge_stack(&work, 1).await.unwrap();
    pass(&work).await;
    work.dequeue(&url(2)).await.unwrap();
    let flows = work.subscribe().borrow().clone();
    let left: Vec<_> = flows.queue.iter().map(|e| (e.number, e.state)).collect();
    assert_eq!(left, [(1, State::Merged)], "without a word of blame");
}

#[tokio::test]
async fn a_pushed_fix_clears_why_the_merge_stopped() {
    let world = World::new();
    world.stack();
    world.checks(1, "FAILURE");
    let work = world.work();
    merge_stack(&work, 1).await.unwrap();
    settle(&work).await;
    work.stack(&url(1)).await.unwrap();
    assert_eq!(shown(&work, 1).2.as_deref(), Some("Check build failed"));
    amend_bottom(&world);
    work.stack(&url(1)).await.unwrap();
    assert!(work.subscribe().borrow().queue.is_empty());
}

#[tokio::test]
async fn a_conflict_says_when_its_chat_has_finished() {
    let world = World::new();
    world.open(1, "main", "a.txt", "a\n");
    world.open(2, "change-1", "shared.txt", "from two\n");
    world.push_elsewhere("change-1", "shared.txt", "from one\n");
    let chat = world.second_chat();
    let work = world.work();
    restacked(&work, 1).await;
    let age = || {
        work.change(|state| state.restacks[0].view.updated_at -= 60_000)
            .unwrap()
    };
    world.host.busy.lock().unwrap().push("two".into());
    age();
    work.follow_chats().await;
    assert_eq!(restack_state(&work).0, RestackState::Conflict);

    // It ends its turn without a push.
    world.host.busy.lock().unwrap().clear();
    work.follow_chats().await;
    assert_eq!(
        restack_state(&work),
        (
            RestackState::Failed,
            Some(
                "#2 conflicts with #1 in shared.txt. “Second change” stopped before resolving it."
                    .into()
            )
        )
    );

    // Asked again, it does what it should.
    restacked(&work, 1).await;
    age();
    sh(&chat, &["fetch", "--quiet", "origin"]);
    sh(&chat, &["reset", "--quiet", "--hard", "origin/change-1"]);
    write(&chat, "shared.txt", "from both\n");
    sh(&chat, &["commit", "--quiet", "-m", "Change 2"]);
    sh(&chat, &["push", "--quiet", "--force", "origin", "change-2"]);
    work.follow_chats().await;
    assert!(work.subscribe().borrow().restacks.is_empty());
}

#[tokio::test]
async fn a_pull_request_folded_into_the_one_above_keeps_its_commits() {
    let world = World::new();
    world.stack();
    let work = world.work();
    work.stack(&url(2)).await.unwrap();
    // #1 is closed, and #2 goes to main with both changes.
    let kept = world.head("change-1");
    world.change(1, |pr| {
        pr.state = "CLOSED";
        pr.kept = Some(kept);
    });
    world.change(2, |pr| pr.base = "main".into());
    world.push_elsewhere("main", "other.txt", "other work\n");
    merge_stack(&work, 2).await.unwrap();
    settle(&work).await;
    assert_eq!(shown(&work, 2).0, State::Merged);
    assert_eq!(shown(&work, 3).0, State::Merged);
    assert_eq!(
        (world.on_main("a.txt"), world.on_main("b.txt")),
        ("a".into(), "b".into())
    );
}

#[tokio::test]
async fn one_whose_base_merged_elsewhere_keeps_its_commits() {
    let world = World::new();
    world.stack();
    let work = world.work();
    work.stack(&url(2)).await.unwrap();
    let kept = world.head("change-1");
    world.change(1, |pr| {
        pr.state = "MERGED";
        pr.base = "elsewhere".into();
        pr.kept = Some(kept);
    });
    world.change(2, |pr| pr.base = "main".into());
    world.push_elsewhere("main", "other.txt", "other work\n");
    queue(&work, 2).await.unwrap();
    settle(&work).await;
    assert_eq!(shown(&work, 2).0, State::Merged);
    assert_eq!(world.on_main("a.txt"), "a");
}

/// #2 with the trunk merged in and `file` changed in that merge commit.
fn merge_trunk_into_second(world: &World, trunk_file: &str, file: &str, text: &str) {
    world.push_elsewhere("main", trunk_file, text);
    let root = &world.host.root;
    sh(root, &["fetch", "--quiet", "origin"]);
    sh(root, &["checkout", "--quiet", "change-2"]);
    sh(
        root,
        &["merge", "--quiet", "--no-commit", "--no-ff", "origin/main"],
    );
    write(root, file, text);
    sh(root, &["commit", "--quiet", "-m", "Merge main"]);
    sh(root, &["push", "--quiet", "origin", "change-2"]);
    sh(root, &["checkout", "--quiet", "main"]);
}

#[tokio::test]
async fn a_change_made_in_a_merge_commit_survives_a_restack_and_a_merge() {
    let world = World::new();
    world.open(1, "main", "a.txt", "a\n");
    world.open(2, "change-1", "b.txt", "calls old\n");
    merge_trunk_into_second(&world, "main.txt", "b.txt", "calls new\n");
    amend_bottom(&world);
    let work = world.work();
    restacked(&work, 1).await;
    assert_eq!(restack_state(&work).0, RestackState::Done);
    let bare = &world.github.bare;
    assert_eq!(sh(bare, &["show", "change-2:b.txt"]), "calls new");
    assert_eq!(
        sh(bare, &["rev-list", "--merges", "change-1..change-2"]),
        "",
        "a stack stays linear"
    );

    merge_trunk_into_second(&world, "later.txt", "b.txt", "calls newer\n");
    merge_stack(&work, 2).await.unwrap();
    settle(&work).await;
    assert_eq!(shown(&work, 2), (State::Merged, None, None));
    assert_eq!(world.on_main("b.txt"), "calls newer");
}

#[tokio::test]
async fn trunk_commits_merged_into_a_branch_are_not_replayed() {
    let world = World::new();
    world.open(1, "main", "a.txt", "a\n");
    world.open(2, "change-1", "b.txt", "b\n");
    merge_trunk_into_second(&world, "main.txt", "b.txt", "one\n");
    world.push_elsewhere("main", "main.txt", "two\n");
    let work = world.work();
    work.stack(&url(2)).await.unwrap();
    merge_stack(&work, 2).await.unwrap();
    settle(&work).await;
    assert_eq!(shown(&work, 2), (State::Merged, None, None));
    assert_eq!(world.on_main("main.txt"), "two");
    assert_eq!(world.on_main("b.txt"), "one");
}

#[tokio::test]
async fn a_rebase_that_loses_nothing_adds_no_commit() {
    let world = World::new();
    world.open(1, "main", "a.txt", "a\n");
    world.open(2, "change-1", "b.txt", "b\n");
    merge_trunk_into_second(&world, "main.txt", "b.txt", "b\n");
    amend_bottom(&world);
    let work = world.work();
    restacked(&work, 1).await;
    assert_eq!(restack_state(&work).0, RestackState::Done);
    let commits = world.commits("change-1", "change-2");
    assert!(
        !commits.iter().any(|c| c.starts_with("Keep")),
        "{commits:?}"
    );
}

#[tokio::test]
async fn the_rest_merges_after_the_bottom_one_was_merged_by_hand() {
    for whole in [true, false] {
        let world = World::new();
        world.open(1, "main", "a.txt", "a\n");
        world.open(2, "change-1", "a.txt", "a, then more\n");
        world.open(3, "change-2", "c.txt", "c\n");
        let work = world.work();
        work.stack(&url(2)).await.unwrap();
        // Its branch is still there, so #2 still targets it.
        merge_bottom(&world, &work).await;
        if whole {
            merge_stack(&work, 3).await.unwrap();
        } else {
            queue(&work, 2).await.unwrap();
        }
        settle(&work).await;
        assert_eq!(shown(&work, 2), (State::Merged, None, None));
        assert_eq!(world.on_main("a.txt"), "a, then more");
        if whole {
            assert_eq!(shown(&work, 3), (State::Merged, None, None));
        }
    }
}

#[tokio::test]
async fn one_taken_out_while_github_gets_it_does_not_stay_there() {
    let world = World::new();
    world.open(1, "main", "a.txt", "a\n");
    world.github().own_queue = true;
    let work = world.work();
    queue(&work, 1).await.unwrap();
    // The request is on its way, and GitHub has nothing yet.
    let entry = work.store().state.queue[0].clone();
    work.change(|state| state.queue[0].merging = Some((entry.head, crate::now_ms())))
        .unwrap();
    work.dequeue(&url(1)).await.unwrap();
    assert!(work.subscribe().borrow().queue.is_empty());
    work.withdraw(&mut Schedule::default()).await;
    // It gets there, and the engine was restarted meanwhile.
    world.github().in_queue.insert(1, "QUEUED");
    drop(work);
    let work = world.work();
    // GitHub doesn't let it go at first.
    world.github().locked = 1;
    work.withdraw(&mut Schedule::default()).await;
    assert_eq!(world.github().in_queue.len(), 1);
    work.withdraw(&mut Schedule::default()).await;
    assert!(world.github().in_queue.is_empty());
    // Whoever puts it back there now means it.
    world.github().in_queue.insert(1, "QUEUED");
    work.withdraw(&mut Schedule::default()).await;
    assert_eq!(world.github().in_queue.len(), 1);
}

#[tokio::test]
async fn a_restack_interrupted_offline_waits_for_the_remote() {
    let world = World::new();
    world.stack();
    amend_bottom(&world);
    let root = world.host.root.clone();
    let rewrite = format!("url.{}.insteadOf", world.github.bare.display());
    let github = "https://github.com/acme/app.git";
    {
        let work = world.work();
        let restack = work.restack(request(1)).await.unwrap();
        // Stopped before it got anywhere.
        work.shutdown();
        work.update_restack(&restack.id, |view| view.state = RestackState::Running);
    }
    sh(&root, &["config", "--unset", &rewrite]);
    sh(&root, &["config", "url./nowhere/x.git.insteadOf", github]);
    let work = world.work();
    let resuming = tokio::spawn({
        let work = work.clone();
        async move { work.resume_restacks().await }
    });
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(restack_state(&work).0, RestackState::Running);
    sh(
        &root,
        &["config", "--unset", "url./nowhere/x.git.insteadOf"],
    );
    sh(&root, &["config", &rewrite, github]);
    resuming.await.unwrap();
    assert_eq!(restack_state(&work), (RestackState::Done, None));
}

#[tokio::test]
async fn a_conflict_while_merging_says_which_chat_has_it() {
    let world = World::new();
    world.open(1, "main", "shared.txt", "from one\n");
    world.open(2, "change-1", "b.txt", "b\n");
    let chat = world.second_chat();
    // #2 builds on what #1 changed, and main changed it too.
    write(&chat, "shared.txt", "from two\n");
    sh(&chat, &["commit", "--quiet", "-m", "More of change 2"]);
    sh(&chat, &["push", "--quiet", "origin", "change-2"]);
    let work = world.work();
    merge_stack(&work, 2).await.unwrap();
    pass(&work).await;
    assert_eq!(shown(&work, 1).0, State::Merged);
    world.push_elsewhere("main", "shared.txt", "from main\n");
    settle(&work).await;
    assert_eq!(
        shown(&work, 2),
        (State::Removed, None, Some("Conflicts with main".into()))
    );
    let says = |text: &str| {
        Some(format!(
            "#2 conflicts with main in shared.txt. “Second change” {text}"
        ))
    };
    assert_eq!(
        restack_state(&work),
        (RestackState::Conflict, says("is resolving it."))
    );
    let sent = world.host.sent.lock().unwrap().len();
    assert_eq!(sent, 1);

    // Reading the stack doesn't take a branch on the old main for resolved.
    work.stack(&url(2)).await.unwrap();
    let age = || {
        work.change(|state| state.restacks[0].view.updated_at -= 60_000)
            .unwrap()
    };
    // Its agent was stopped, with a message still waiting.
    age();
    world.host.paused.lock().unwrap().push("two".into());
    work.follow_chats().await;
    assert_eq!(
        restack_state(&work),
        (RestackState::Failed, says("stopped before resolving it."))
    );

    // Read and cleared, on the board too.
    work.dequeue(&url(2)).await.unwrap();
    let flows = work.subscribe().borrow().clone();
    assert!(flows.restacks.is_empty());
    assert!(flows.queue.iter().all(|e| e.state == State::Merged));
}

#[tokio::test]
async fn a_merge_conflict_ends_once_the_branch_has_the_new_trunk() {
    let world = World::new();
    world.open(1, "main", "a.txt", "a\n");
    world.open(2, "change-1", "shared.txt", "from two\n");
    let chat = world.second_chat();
    let work = world.work();
    merge_stack(&work, 2).await.unwrap();
    pass(&work).await;
    world.push_elsewhere("main", "shared.txt", "from main\n");
    settle(&work).await;
    assert_eq!(restack_state(&work).0, RestackState::Conflict);
    work.stack(&url(2)).await.unwrap();
    assert_eq!(restack_state(&work).0, RestackState::Conflict);
    sh(&chat, &["fetch", "--quiet", "origin"]);
    sh(&chat, &["reset", "--quiet", "--hard", "origin/main"]);
    write(&chat, "shared.txt", "from both\n");
    sh(&chat, &["commit", "--quiet", "-m", "Change 2"]);
    sh(&chat, &["push", "--quiet", "--force", "origin", "change-2"]);
    work.stack(&url(2)).await.unwrap();
    let flows = work.subscribe().borrow().clone();
    assert!(flows.restacks.is_empty());
    assert!(flows.queue.iter().all(|e| e.state == State::Merged));
}

#[tokio::test]
async fn a_refused_pull_request_on_top_says_why_and_where_its_branch_is() {
    let world = World::new();
    world.open(1, "main", "a.txt", "a\n");
    world.github().refuse = Some("A pull request already exists for acme:zuse/on-top.");
    let work = world.work();
    let started = work
        .start_on_top(StartStackedPullRequest {
            url: url(1),
            chat_id: None,
            title: "The next step".into(),
        })
        .await
        .unwrap();
    assert_eq!((started.url, started.chat_id.as_str()), (None, "new"));
    assert_eq!(
        started.refused.as_deref(),
        Some("A pull request already exists for acme:zuse/on-top.")
    );
    assert_eq!(world.commits("change-1", "zuse/on-top"), ["The next step"]);
}

#[tokio::test]
async fn a_checkout_moves_only_from_the_commit_it_was_seen_at() {
    let world = World::new();
    world.stack();
    let chat = world.second_chat();
    let (seen, new) = (world.head("change-2"), world.head("change-3"));
    let at = |dir: &Path| sh(dir, &["rev-parse", "change-2"]);

    // Committed between the look and the move.
    sh(&chat, &["commit", "--quiet", "--allow-empty", "-m", "Mine"]);
    let mine = at(&chat);
    let moved = git::move_checkout(&chat, "change-2", &seen, &new).await;
    assert!(moved.is_err());
    assert_eq!(at(&chat), mine);
    assert_eq!(sh(&chat, &["status", "--porcelain"]), "");
    sh(&chat, &["reset", "--quiet", "--hard", &seen]);

    // Another branch checked out there meanwhile, at the same commit.
    sh(&chat, &["checkout", "--quiet", "-b", "aside"]);
    let moved = git::move_checkout(&chat, "change-2", &seen, &new).await;
    assert!(moved.is_err());
    assert_eq!(
        sh(&chat, &["rev-parse", "aside", "change-2"]),
        format!("{seen}\n{seen}")
    );
    sh(&chat, &["checkout", "--quiet", "change-2"]);

    // An edit in the way.
    std::fs::write(chat.join("c.txt"), "mine\n").unwrap();
    let moved = git::move_checkout(&chat, "change-2", &seen, &new).await;
    assert!(moved.is_err());
    assert_eq!(at(&chat), seen);
    assert_eq!(sh(&chat, &["status", "--porcelain"]), "?? c.txt");
    std::fs::remove_file(chat.join("c.txt")).unwrap();

    // One that isn't stays.
    std::fs::write(chat.join("b.txt"), "mine\n").unwrap();
    git::move_checkout(&chat, "change-2", &seen, &new)
        .await
        .unwrap();
    assert_eq!(at(&chat), new);
    assert_eq!(sh(&chat, &["status", "--porcelain"]), "M b.txt");

    // One saved again without a change isn't in the way.
    let file = chat.join("c.txt");
    let (seen, old) = (new, std::fs::read(&file).unwrap());
    std::fs::write(&file, "next\n").unwrap();
    sh(&chat, &["commit", "--quiet", "-m", "Next", "c.txt"]);
    let new = at(&chat);
    sh(&chat, &["reset", "--quiet", "--keep", &seen]);
    std::fs::write(&file, old).unwrap();
    let earlier = std::time::SystemTime::now() - Duration::from_secs(60);
    let saved = std::fs::File::options().write(true).open(&file).unwrap();
    saved.set_modified(earlier).unwrap();
    git::move_checkout(&chat, "change-2", &seen, &new)
        .await
        .unwrap();
    assert_eq!(at(&chat), new);
    assert_eq!(sh(&chat, &["status", "--porcelain"]), "M b.txt");
}

#[tokio::test]
async fn a_stack_uses_the_queue_of_the_branch_it_ends_on() {
    for whole in [true, false] {
        let world = World::new();
        world.stack();
        world.github().own_queue = true;
        let work = world.work();
        let stack = work.stack(&url(3)).await.unwrap();
        assert_eq!(stack.merge_service, MergeService::Github);
        if whole {
            merge_stack(&work, 3).await.unwrap();
        } else {
            for number in 1..=3 {
                queue(&work, number).await.unwrap();
            }
        }
        let flows = work.subscribe().borrow().clone();
        assert_eq!(flows.queue.len(), 3);
        for entry in flows.queue {
            assert_eq!(entry.service, MergeService::Github, "#{}", entry.number);
        }
    }
    // Queued while it still targets the merged one's branch.
    let world = World::new();
    world.stack();
    let work = world.work();
    work.stack(&url(2)).await.unwrap();
    merge_bottom(&world, &work).await;
    world.github().own_queue = true;
    queue(&work, 2).await.unwrap();
    settle(&work).await;
    assert_eq!(world.base_of(2), "main");
    let entry = work.subscribe().borrow().queue[0].clone();
    assert_eq!(entry.service, MergeService::Github);
    assert_eq!(entry.state, State::WaitingForChecks);
}

#[tokio::test]
async fn one_whose_base_changed_as_it_merged_does_not_take_the_rest_along() {
    let world = World::new();
    world.stack();
    world.github().merges_into = Some("elsewhere");
    let work = world.work();
    merge_stack(&work, 1).await.unwrap();
    let before = world.head("change-2");
    settle(&work).await;
    assert_eq!(shown(&work, 1).0, State::Merged);
    assert_eq!(
        shown(&work, 2).2.as_deref(),
        Some("#1 below it didn't merge into main")
    );
    assert_eq!(world.head("change-2"), before);
    assert_eq!(world.merges(), ["merge 1"]);
}

#[tokio::test]
async fn one_taken_out_while_it_is_looked_at_is_not_rebased() {
    let world = World::new();
    world.stack();
    let work = world.work();
    merge_stack(&work, 2).await.unwrap();
    pass(&work).await;
    assert_eq!(shown(&work, 1).0, State::Merged);
    let before = world.head("change-2");
    let id = work
        .store()
        .state
        .queue
        .iter()
        .find(|entry| entry.view.number == 2)
        .unwrap()
        .id
        .clone();
    let taking = work.clone();
    world.github().on_compare = Some(Box::new(move || {
        taking.change(|state| state.take_out(&id)).unwrap();
    }));
    settle(&work).await;
    assert!(world.github().on_compare.is_none(), "it was compared");
    assert_eq!(world.head("change-2"), before);
    assert_eq!(world.base_of(2), "change-1");
}

#[tokio::test]
async fn a_conflict_with_the_trunk_can_be_restacked_again() {
    let world = World::new();
    world.open(1, "main", "a.txt", "a\n");
    world.open(2, "change-1", "shared.txt", "from two\n");
    let chat = world.second_chat();
    let work = world.work();
    // The first look at this stack is after the bottom one merged.
    merge_bottom(&world, &work).await;
    world.push_elsewhere("main", "shared.txt", "from main\n");
    restacked(&work, 2).await;
    assert_eq!(restack_state(&work).0, RestackState::Conflict);
    assert_eq!(world.base_of(2), "main", "its base is right already");

    // The chat stops without resolving it.
    work.change(|state| state.restacks[0].view.updated_at -= 60_000)
        .unwrap();
    work.follow_chats().await;
    assert_eq!(restack_state(&work).0, RestackState::Failed);
    assert!(needs_restack(&work.stack(&url(2)).await.unwrap()));

    // Asked again, it stops at the same place instead of finding nothing.
    restacked(&work, 2).await;
    assert_eq!(restack_state(&work).0, RestackState::Conflict);
    let sent = world.host.sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0], sent[1]);

    sh(&chat, &["fetch", "--quiet", "origin"]);
    sh(&chat, &["reset", "--quiet", "--hard", "origin/main"]);
    write(&chat, "shared.txt", "from both\n");
    sh(&chat, &["commit", "--quiet", "-m", "Change 2"]);
    sh(&chat, &["push", "--quiet", "--force", "origin", "change-2"]);
    assert!(!needs_restack(&work.stack(&url(2)).await.unwrap()));
    assert!(work.subscribe().borrow().restacks.is_empty());
}

#[tokio::test]
async fn a_restack_under_way_outlasts_finished_ones() {
    let world = World::new();
    let work = world.work();
    let restack = |ix: u64, state| store::Restacking {
        view: zuse_protocol::pull_request_flows::Restack {
            id: ix.to_string(),
            repository: "acme/app".into(),
            state,
            ..Default::default()
        },
        url: url(ix),
        chat_id: None,
        onto: None,
    };
    work.change(|state| {
        state.restacks.push(restack(0, RestackState::Running));
        for ix in 1..=30 {
            state.restacks.push(restack(ix, RestackState::Done));
        }
    })
    .unwrap();
    let kept = work.store().state.restacks.clone();
    assert_eq!(kept.len(), 20);
    assert_eq!(
        (kept[0].view.id.as_str(), kept[1].view.id.as_str()),
        ("0", "12")
    );
}

#[tokio::test]
async fn closing_waits_for_a_pull_request_being_started() {
    let world = World::new();
    world.open(1, "main", "a.txt", "a\n");
    let work = world.work();
    let request = json!({ "url": url(1), "title": "The next step" });
    // Whoever asked for it is gone right away.
    tokio::select! {
        biased;
        _ = work.handle(methods::START_STACKED_PULL_REQUEST, request) => {}
        _ = tokio::task::yield_now() => {}
    }
    assert!(world.host.chats.lock().unwrap().is_empty());
    work.shutdown();
    work.finish_starting().await;
    assert_eq!(world.host.chats.lock().unwrap().len(), 1);
    assert_eq!(world.host.followed.lock().unwrap().len(), 1);
}
