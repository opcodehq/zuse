//! Reviews against a GitHub that keeps what it is told, and can lose the
//! answer, refuse, or stop working at any step.
use super::*;
use crate::source_control::{ProcessOutput, ProcessRequest, ProcessRunError, ProcessRunner};
use async_trait::async_trait;
use serde_json::json;
use std::collections::{BTreeMap, VecDeque};
use zuse_protocol::{
    code_review::FindingSide,
    pull_request_review::{ReviewSend, ReviewVerdict},
};

const URL: &str = "https://github.com/acme/app/pull/7";
const HEAD: &str = "1111111111111111111111111111111111111111";
const NEXT: &str = "2222222222222222222222222222222222222222";
const BASE: &str = "0000000000000000000000000000000000000000";

/// Which request something happens to.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Read,
    Start,
    Fill,
    Submit,
    State,
    Delete,
    Resolve,
    Mark,
    Threads,
}

#[derive(Clone, Copy, Debug)]
enum Fault {
    /// The request never arrived.
    LostBefore,
    /// GitHub did it, and the answer was lost.
    LostAfter,
    RateLimited,
    /// A server error in the middle of it.
    GaveUp,
    Refused(&'static str),
}

#[derive(Clone, Debug, Default)]
struct Review {
    id: String,
    /// Absent until it is published.
    event: Option<String>,
    body: String,
    commit: String,
    comments: Vec<Value>,
}

struct Site {
    head: String,
    diffs: HashMap<String, String>,
    reviews: Vec<Review>,
    created: usize,
    faults: VecDeque<(Step, Fault)>,
    writes: Vec<Step>,
    own: bool,
    archived: bool,
    locked: bool,
    permission: &'static str,
    scopes: Option<&'static str>,
    viewed: BTreeMap<String, &'static str>,
    resolved: BTreeMap<String, bool>,
    /// Lines GitHub doesn't take a comment on, whatever the diff says.
    closed_lines: Vec<u64>,
}

impl Site {
    fn published(&self) -> Vec<&Review> {
        self.reviews.iter().filter(|r| r.event.is_some()).collect()
    }

    fn pending(&self) -> Vec<&Review> {
        self.reviews.iter().filter(|r| r.event.is_none()).collect()
    }

    fn answer(&mut self, step: Step, vars: &Value) -> Value {
        let id = vars["id"].as_str().unwrap_or_default().to_owned();
        let refuse = |message: &str| json!({ "data": null, "errors": [{ "message": message }] });
        if !matches!(step, Step::Read | Step::State | Step::Threads) {
            self.writes.push(step);
        }
        match step {
            Step::Read => json!({ "data": {
                "viewer": { "login": "sam" },
                "repository": {
                    "isArchived": self.archived,
                    "viewerPermission": self.permission,
                    "pullRequest": {
                        "id": "PR", "headRefOid": self.head, "baseRefOid": BASE,
                        "locked": self.locked, "viewerDidAuthor": self.own,
                        "reviews": { "nodes": self.pending().iter().map(|r| json!({
                            "id": r.id, "body": r.body, "viewerDidAuthor": true,
                            "comments": { "totalCount": r.comments.len() },
                        })).collect::<Vec<_>>() },
                        "files": {
                            "pageInfo": { "hasNextPage": false, "endCursor": null },
                            "nodes": self.viewed.iter().map(|(path, state)| json!({
                                "path": path, "viewerViewedState": state,
                            })).collect::<Vec<_>>(),
                        },
                    },
                },
            } }),
            Step::Start => {
                if !self.pending().is_empty() {
                    return refuse("User can only have one pending review per pull request");
                }
                self.created += 1;
                let id = format!("R{}", self.created);
                self.reviews.push(Review {
                    id: id.clone(),
                    commit: vars["head"].as_str().unwrap().to_owned(),
                    ..Default::default()
                });
                json!({ "data": { "addPullRequestReview": { "pullRequestReview": { "id": id } } } })
            }
            Step::Fill => {
                let mut data = serde_json::Map::new();
                for ix in 0.. {
                    let Some(input) = vars.get(format!("i{ix}")) else {
                        break;
                    };
                    let line = input["line"].as_u64();
                    let placed = if line.is_some_and(|line| self.closed_lines.contains(&line)) {
                        Value::Null
                    } else {
                        let review = self
                            .reviews
                            .iter_mut()
                            .find(|r| input["pullRequestReviewId"] == r.id.as_str())
                            .unwrap();
                        assert!(
                            review.event.is_none(),
                            "comments go in before it is published"
                        );
                        review.comments.push(input.clone());
                        json!({ "id": "new" })
                    };
                    data.insert(format!("c{ix}"), json!({ "placed": placed }));
                }
                json!({ "data": data })
            }
            Step::Submit => {
                let review = self.reviews.iter_mut().find(|r| r.id == id).unwrap();
                if review.event.is_some() {
                    return refuse("Can not submit a review that was submitted already.");
                }
                review.event = vars["event"].as_str().map(str::to_owned);
                review.body = vars["body"].as_str().unwrap_or_default().to_owned();
                json!({ "data": { "submitPullRequestReview": { "pullRequestReview": { "url": format!("{URL}#{id}") } } } })
            }
            Step::State => {
                let node = self.reviews.iter().find(|r| r.id == id).map(|r| {
                    json!({
                        "state": if r.event.is_some() { "COMMENTED" } else { "PENDING" },
                        "url": format!("{URL}#{id}"),
                    })
                });
                match node {
                    Some(node) => json!({ "data": { "node": node } }),
                    None => json!({ "data": { "node": null }, "errors": [
                        { "type": "NOT_FOUND", "path": ["node"], "message": "Could not resolve to a node" }
                    ] }),
                }
            }
            Step::Delete => {
                if self.published().iter().any(|r| r.id == id) {
                    return refuse("Can not delete a non-pending pull request review");
                }
                self.reviews.retain(|r| r.id != id);
                json!({ "data": { "deletePullRequestReview": { "pullRequestReview": { "id": id } } } })
            }
            Step::Resolve | Step::Mark | Step::Threads => unreachable!(),
        }
    }
}

struct GitHub(Mutex<Site>);

impl GitHub {
    fn site(&self) -> MutexGuard<'_, Site> {
        self.0.lock().unwrap()
    }
}

fn output(body: Value, scopes: Option<&str>) -> ProcessOutput {
    let scopes = scopes.map_or_else(String::new, |s| format!("X-Oauth-Scopes: {s}\r\n"));
    ProcessOutput {
        success: body["errors"].is_null(),
        stdout: format!("HTTP/2.0 200 OK\r\n{scopes}\r\n{body}").into_bytes(),
        stderr: Vec::new(),
        stdout_truncated: false,
    }
}

fn failure(stderr: &str) -> ProcessOutput {
    ProcessOutput {
        success: false,
        stdout: Vec::new(),
        stderr: stderr.as_bytes().to_vec(),
        stdout_truncated: false,
    }
}

#[async_trait]
impl ProcessRunner for GitHub {
    async fn run(&self, request: ProcessRequest) -> Result<ProcessOutput, ProcessRunError> {
        tokio::task::yield_now().await;
        let mut site = self.site();
        if let Some(range) = request
            .args
            .iter()
            .find_map(|arg| arg.split("/compare/").nth(1))
        {
            let head = range.split("...").nth(1).unwrap();
            return Ok(match site.diffs.get(head) {
                Some(diff) => ProcessOutput {
                    success: true,
                    ..failure_with(diff)
                },
                None => failure("HTTP 502"),
            });
        }
        let Some(stdin) = &request.stdin else {
            return Ok(failure("not part of this test"));
        };
        let body: Value = serde_json::from_slice(stdin).unwrap();
        let (query, vars) = (body["query"].as_str().unwrap(), &body["variables"]);
        let step = [
            ("viewerPermission", Step::Read),
            ("addPullRequestReview(", Step::Start),
            (" c0:", Step::Fill),
            ("submitPullRequestReview(", Step::Submit),
            ("deletePullRequestReview(", Step::Delete),
            ("on PullRequestReview ", Step::State),
            ("esolveReviewThread(", Step::Resolve),
            ("arkFileAsViewed(", Step::Mark),
            ("reviewThreads(", Step::Threads),
        ]
        .into_iter()
        .find_map(|(sign, step)| query.contains(sign).then_some(step))
        .unwrap_or_else(|| panic!("unexpected request: {query}"));
        let fault = match site.faults.front() {
            Some((at, _)) if *at == step => site.faults.pop_front().map(|(_, fault)| fault),
            _ => None,
        };
        match fault {
            Some(Fault::LostBefore) => return Err(ProcessRunError::Timeout),
            Some(Fault::RateLimited) => {
                return Ok(failure("gh: API rate limit exceeded (HTTP 403)"));
            }
            Some(Fault::GaveUp) => {
                return Ok(output(
                    json!({ "data": null, "errors": [
                        { "message": "Something went wrong while executing your query." }
                    ] }),
                    None,
                ));
            }
            Some(Fault::Refused(message)) => {
                return Ok(output(
                    json!({ "data": null, "errors": [{ "type": "FORBIDDEN", "message": message }] }),
                    None,
                ));
            }
            Some(Fault::LostAfter) | None => {}
        }
        let answer = match step {
            Step::Resolve => {
                site.writes.push(step);
                let open = query.contains("unresolve");
                site.resolved
                    .insert(vars["id"].as_str().unwrap().to_owned(), !open);
                json!({ "data": {} })
            }
            Step::Mark => {
                site.writes.push(step);
                for path in vars.as_object().unwrap().iter() {
                    if let (true, Some(path)) =
                        (path.0.starts_with('p') && path.0 != "pull", path.1.as_str())
                    {
                        if query.contains("unmark") {
                            site.viewed.remove(path);
                        } else {
                            site.viewed.insert(path.to_owned(), "VIEWED");
                        }
                    }
                }
                json!({ "data": {} })
            }
            Step::Threads => {
                let nodes: Vec<Value> = site
                    .pending()
                    .iter()
                    .flat_map(|review| &review.comments)
                    .cloned()
                    .collect();
                return Ok(ProcessOutput {
                    success: true,
                    ..failure_with(
                        &json!({ "data": { "repository": { "pullRequest": { "reviewThreads": {
                            "pageInfo": { "hasNextPage": false, "endCursor": null },
                            "nodes": nodes,
                        } } } } })
                        .to_string(),
                    )
                });
            }
            step => site.answer(step, vars),
        };
        if matches!(fault, Some(Fault::LostAfter)) {
            return Err(ProcessRunError::Timeout);
        }
        Ok(output(answer, site.scopes))
    }
}

fn failure_with(stdout: &str) -> ProcessOutput {
    ProcessOutput {
        stdout: stdout.as_bytes().to_vec(),
        ..failure("")
    }
}

struct World {
    github: Arc<GitHub>,
    dir: tempfile::TempDir,
}

impl World {
    fn new() -> Self {
        let site = Site {
            head: HEAD.into(),
            diffs: [(HEAD.into(), diff("aa", 10, SUM))].into(),
            reviews: Vec::new(),
            created: 0,
            faults: VecDeque::new(),
            writes: Vec::new(),
            own: false,
            archived: false,
            locked: false,
            permission: "READ",
            scopes: None,
            viewed: BTreeMap::new(),
            resolved: BTreeMap::new(),
            closed_lines: Vec::new(),
        };
        Self {
            github: Arc::new(GitHub(Mutex::new(site))),
            dir: tempfile::tempdir().unwrap(),
        }
    }

    /// The engine, as it comes up on this computer.
    fn engine(&self) -> Desk {
        let github = GitHubCli::with_runner(self.github.clone());
        let work = PullRequestReviews::open(self.dir.path(), github).unwrap();
        let open = work.at(URL).unwrap();
        Desk { work, open }
    }

    fn site(&self) -> MutexGuard<'_, Site> {
        self.github.site()
    }

    fn fault(&self, step: Step, fault: Fault) {
        self.site().faults.push_back((step, fault));
    }

    fn push(&self, head: &str, diff: String) {
        let mut site = self.site();
        site.head = head.into();
        site.diffs.insert(head.into(), diff);
    }
}

struct Desk {
    work: PullRequestReviews,
    open: Arc<Open>,
}

impl Desk {
    fn review(&self) -> PullRequestReview {
        self.open.updates.borrow().clone()
    }

    async fn call(&self, method: &str, params: Value) -> Result<ReviewReply, EngineError> {
        let mut params = params;
        params["url"] = json!(URL);
        let reply = self.work.handle(method, params).await?;
        Ok(serde_json::from_value(reply).unwrap())
    }

    async fn edit(&self, edit: ReviewEdit) -> Result<ReviewReply, EngineError> {
        self.call(methods::EDIT_PULL_REQUEST_REVIEW, json!({ "edit": edit }))
            .await
    }

    async fn comment(&self, id: &str, start: u32, line: u32, body: &str) {
        self.comment_at(HEAD, id, start, line, body).await.unwrap();
    }

    async fn comment_at(
        &self,
        head: &str,
        id: &str,
        start: u32,
        line: u32,
        body: &str,
    ) -> Result<ReviewReply, EngineError> {
        self.edit(ReviewEdit::Comment {
            id: id.into(),
            body: body.into(),
            path: "src/sum.rs".into(),
            side: FindingSide::New,
            start_line: start,
            line,
            head_ref_oid: head.into(),
            base_ref_oid: BASE.into(),
        })
        .await
    }

    async fn send_what(&self, head: &str, what: ReviewSend) -> Option<ReviewProblemKind> {
        let params = json!({ "headRefOid": head, "what": what });
        self.call(methods::SEND_PULL_REQUEST_REVIEW, params)
            .await
            .unwrap()
            .problem
            .map(|problem| problem.kind)
    }

    /// Press Send on what is on screen.
    async fn send(&self, verdict: ReviewVerdict) -> Option<ReviewProblemKind> {
        let revision = self.review().revision;
        self.send_what(HEAD, ReviewSend::Review { verdict, revision })
            .await
    }

    async fn refresh(&self) {
        self.work.refresh(&self.open).await;
    }

    fn line(&self, id: &str) -> Option<(u32, u32)> {
        let review = self.review();
        let draft = review.draft(id).unwrap();
        match &draft.place {
            zuse_protocol::pull_request_review::DraftPlace::Lines(lines) if !draft.misplaced => {
                Some((lines.start_line, lines.line))
            }
            _ => None,
        }
    }
}

const SUM: &[&str] = &[
    " fn sum(items: &[u32]) -> u32 {",
    "+    let mut sum = 0;",
    "+    for item in items {",
    "+        sum += item;",
    "+    }",
    "+    sum",
    " }",
];

fn diff(blob: &str, start: u32, lines: &[&str]) -> String {
    let old = lines.iter().filter(|line| !line.starts_with('+')).count();
    let new = lines.iter().filter(|line| !line.starts_with('-')).count();
    format!(
        "diff --git a/src/sum.rs b/src/sum.rs\nindex 00..{blob} 100644\n--- a/src/sum.rs\n+++ b/src/sum.rs\n@@ -10,{old} +{start},{new} @@\n{}\n",
        lines.join("\n")
    )
}

#[tokio::test(start_paused = true)]
async fn nothing_reaches_github_before_send_and_drafts_survive_a_restart() {
    let world = World::new();
    let desk = world.engine();
    desk.refresh().await;
    desk.comment("a", 13, 13, "Overflows").await;
    desk.edit(ReviewEdit::Reply {
        id: "b".into(),
        thread_id: "T1".into(),
        body: "Agreed".into(),
    })
    .await
    .unwrap();
    desk.edit(ReviewEdit::Text {
        id: "a".into(),
        body: "This overflows".into(),
    })
    .await
    .unwrap();
    desk.edit(ReviewEdit::Summary {
        body: "Nearly there".into(),
    })
    .await
    .unwrap();
    let written = desk.review();
    drop(desk);

    let review = world.engine().review();
    assert_eq!(review.drafts, written.drafts);
    assert_eq!(review.drafts[0].body, "This overflows");
    assert_eq!(review.summary, "Nearly there");
    assert!(world.site().writes.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_review_arrives_as_one_with_its_comments_and_verdict() {
    let world = World::new();
    let desk = world.engine();
    desk.comment("a", 12, 14, "Use an iterator").await;
    desk.edit(ReviewEdit::Reply {
        id: "b".into(),
        thread_id: "T1".into(),
        body: "Agreed".into(),
    })
    .await
    .unwrap();
    desk.edit(ReviewEdit::Summary {
        body: "Two things".into(),
    })
    .await
    .unwrap();
    assert_eq!(desk.send(ReviewVerdict::RequestChanges).await, None);
    {
        let site = world.site();
        let [review] = site.published()[..] else {
            panic!("one review: {:?}", site.reviews);
        };
        assert_eq!(review.event.as_deref(), Some("REQUEST_CHANGES"));
        assert_eq!(
            (review.body.as_str(), review.commit.as_str()),
            ("Two things", HEAD)
        );
        assert_eq!(review.comments[0]["path"], "src/sum.rs");
        assert_eq!(review.comments[0]["startLine"], 12);
        assert_eq!(review.comments[0]["line"], 14);
        assert_eq!(review.comments[1]["pullRequestReviewThreadId"], "T1");
    }
    let review = desk.review();
    assert!(review.drafts.is_empty() && review.summary.is_empty());
    assert_eq!(review.sent.unwrap().comments, 2);
}

#[tokio::test(start_paused = true)]
async fn pressing_send_twice_posts_once() {
    let world = World::new();
    let desk = world.engine();
    desk.comment("a", 13, 13, "Overflows").await;
    let revision = desk.review().revision;
    let press = || {
        desk.send_what(
            HEAD,
            ReviewSend::Review {
                verdict: ReviewVerdict::Comment,
                revision,
            },
        )
    };
    let (first, second) = tokio::join!(press(), press());
    assert_eq!((first, second), (None, None));
    // And once more when the answer to the first press got lost on the way.
    assert_eq!(press().await, None);
    assert_eq!(world.site().published().len(), 1);

    // The same for a single comment.
    desk.comment("b", 13, 13, "Really").await;
    let now = || desk.send_what(HEAD, ReviewSend::Draft { id: "b".into() });
    tokio::join!(now(), now());
    now().await;
    assert_eq!(world.site().published().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn whatever_breaks_a_review_is_posted_at_most_once_and_never_lost() {
    use Fault::*;
    let steps = [
        Step::Read,
        Step::Start,
        Step::Fill,
        Step::Submit,
        Step::Delete,
        Step::State,
    ];
    for step in steps {
        for fault in [LostBefore, LostAfter, RateLimited, GaveUp] {
            for times in [1, 2, 9] {
                let case = format!("{fault:?} at {step:?}, {times} times");
                let world = World::new();
                let desk = world.engine();
                desk.comment("a", 13, 13, "Overflows").await;
                // These only happen after something else went wrong.
                match step {
                    Step::State => world.fault(Step::Submit, LostBefore),
                    Step::Delete => world.fault(Step::Fill, RateLimited),
                    _ => {}
                }
                for _ in 0..times {
                    world.fault(step, fault);
                }
                let problem = desk.send(ReviewVerdict::Comment).await;
                let posted = world.site().published().len();
                match problem {
                    None => assert_eq!(posted, 1, "{case}"),
                    Some(ReviewProblemKind::Unconfirmed) => {
                        assert!(posted <= 1, "{case}");
                        assert!(desk.review().sending.is_some(), "{case}");
                    }
                    Some(_) => {
                        assert_eq!(posted, 0, "{case}");
                        assert_eq!(desk.review().drafts[0].body, "Overflows", "{case}");
                        assert!(desk.review().sending.is_none(), "{case}");
                    }
                }
                // Zuse restarts, GitHub works again, and the person tries again
                // if there is anything left to send.
                world.site().faults.clear();
                let desk = world.engine();
                desk.refresh().await;
                assert!(desk.review().sending.is_none(), "{case}");
                let settled = world.site().published().len();
                assert_eq!(settled, posted, "{case}: a restart posts nothing");
                assert_eq!(desk.review().drafts.len(), 1 - posted, "{case}");
                if posted == 0 {
                    assert_eq!(desk.send(ReviewVerdict::Comment).await, None, "{case}");
                }
                let site = world.site();
                assert_eq!(site.published().len(), 1, "{case}");
                assert_eq!(site.published()[0].comments.len(), 1, "{case}");
                assert!(site.pending().is_empty(), "{case}: nothing is left behind");
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn an_unconfirmed_review_is_settled_by_asking() {
    let world = World::new();
    let desk = world.engine();
    desk.comment("a", 13, 13, "Overflows").await;
    world.fault(Step::Submit, Fault::LostAfter);
    for _ in 0..4 {
        world.fault(Step::State, Fault::LostBefore);
    }
    assert_eq!(
        desk.send(ReviewVerdict::Comment).await,
        Some(ReviewProblemKind::Unconfirmed)
    );
    // Its text can't change while it may already be public.
    let edit = ReviewEdit::Text {
        id: "a".into(),
        body: "Something else".into(),
    };
    assert!(desk.edit(edit).await.is_err());
    desk.refresh().await;
    let review = desk.review();
    assert!(review.sending.is_none() && review.problem.is_none() && review.drafts.is_empty());
    assert_eq!(review.sent.unwrap().comments, 1);
    assert_eq!(world.site().published().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn comments_follow_new_commits_or_say_they_no_longer_fit() {
    let world = World::new();
    let desk = world.engine();
    desk.comment("loop", 12, 14, "Use an iterator").await;
    desk.comment("last", 15, 15, "Return early").await;
    let mut lines = SUM.to_vec();
    lines[5] = "+    sum.max(1)";
    world.push(NEXT, diff("bb", 30, &lines));

    // What was on screen isn't what GitHub has anymore.
    assert_eq!(
        desk.send(ReviewVerdict::Approve).await,
        Some(ReviewProblemKind::NewCommits)
    );
    assert_eq!(desk.line("loop"), Some((32, 34)));
    assert_eq!(desk.line("last"), None);
    assert_eq!(desk.review().draft("last").unwrap().body, "Return early");

    let revision = desk.review().revision;
    let what = ReviewSend::Review {
        verdict: ReviewVerdict::Comment,
        revision,
    };
    assert_eq!(desk.send_what(NEXT, what).await, None);
    assert_eq!(world.site().published()[0].comments[0]["line"], 34);
    // The one without a place is still here, and can become a summary.
    desk.edit(ReviewEdit::MoveToSummary { id: "last".into() })
        .await
        .unwrap();
    let review = desk.review();
    assert!(review.drafts.is_empty());
    assert_eq!(
        review.summary,
        "`src/sum.rs:15`\n```\n    sum\n```\nReturn early"
    );
}

#[tokio::test(start_paused = true)]
async fn a_comment_is_kept_when_the_changes_cannot_be_read() {
    let world = World::new();
    let diff = world.site().diffs.remove(HEAD).unwrap();
    let desk = world.engine();
    desk.comment("a", 13, 13, "Overflows").await;
    desk.refresh().await;
    assert_eq!(desk.line("a"), Some((13, 13)));
    drop(desk);
    world.site().diffs.insert(HEAD.into(), diff);
    let desk = world.engine();
    desk.refresh().await;
    let review = desk.review();
    let zuse_protocol::pull_request_review::DraftPlace::Lines(lines) = &review.drafts[0].place
    else {
        panic!("on lines");
    };
    assert_eq!(lines.code, "        sum += item;");
    // Lines that aren't part of the changes are turned down while writing.
    assert!(desk.comment_at(HEAD, "b", 90, 90, "x").await.is_err());
}

#[tokio::test(start_paused = true)]
async fn a_line_github_does_not_take_stops_the_review_and_is_named() {
    let world = World::new();
    let desk = world.engine();
    desk.comment("a", 12, 12, "Fine").await;
    desk.comment("b", 14, 14, "Not taken").await;
    world.site().closed_lines.push(14);
    assert_eq!(
        desk.send(ReviewVerdict::Comment).await,
        Some(ReviewProblemKind::Misplaced)
    );
    let review = desk.review();
    assert!(!review.draft("a").unwrap().misplaced);
    assert!(review.draft("b").unwrap().misplaced);
    assert!(world.site().reviews.is_empty());
}

#[tokio::test(start_paused = true)]
async fn what_an_account_may_do_is_known_before_writing() {
    let access = |change: fn(&mut Site)| async move {
        let world = World::new();
        change(&mut world.site());
        let desk = world.engine();
        desk.refresh().await;
        let access = desk.review().access.unwrap();
        assert_eq!(access.login, "sam");
        (access.blocked, access.verdict_blocked)
    };
    assert_eq!(access(|_| ()).await, (None, None));
    assert_eq!(
        access(|site| site.own = true).await,
        (None, Some(ReviewBlock::OwnPullRequest))
    );
    assert_eq!(
        access(|site| site.archived = true).await,
        (Some(ReviewBlock::Archived), None)
    );
    assert_eq!(
        access(|site| site.locked = true).await,
        (Some(ReviewBlock::Locked), None)
    );
    let writer = |site: &mut Site| (site.locked, site.permission) = (true, "WRITE");
    assert_eq!(access(writer).await, (None, None));
    assert_eq!(
        access(|site| site.scopes = Some("gist, read:org")).await,
        (Some(ReviewBlock::ReadOnlySignIn), None)
    );
    assert_eq!(
        access(|site| site.scopes = Some("gist, repo")).await,
        (None, None)
    );
}

#[tokio::test(start_paused = true)]
async fn approving_your_own_pull_request_never_starts() {
    let world = World::new();
    world.site().own = true;
    let desk = world.engine();
    desk.comment("a", 13, 13, "Note to self").await;
    assert_eq!(
        desk.send(ReviewVerdict::Approve).await,
        Some(ReviewProblemKind::NotAllowed)
    );
    assert!(world.site().writes.is_empty());
    assert_eq!(desk.send(ReviewVerdict::Comment).await, None);
}

#[tokio::test(start_paused = true)]
async fn a_sign_in_that_turns_out_to_be_read_only_is_remembered() {
    let world = World::new();
    let desk = world.engine();
    desk.comment("a", 13, 13, "Overflows").await;
    world.fault(
        Step::Start,
        Fault::Refused("Resource not accessible by personal access token"),
    );
    assert_eq!(
        desk.send(ReviewVerdict::Comment).await,
        Some(ReviewProblemKind::NotAllowed)
    );
    let review = desk.review();
    assert_eq!(
        review.access.unwrap().blocked,
        Some(ReviewBlock::ReadOnlySignIn)
    );
    assert_eq!(review.drafts.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_single_comment_leaves_the_rest_as_drafts() {
    let world = World::new();
    let desk = world.engine();
    desk.comment("a", 13, 13, "Now").await;
    desk.comment("b", 14, 14, "Later").await;
    desk.edit(ReviewEdit::Summary {
        body: "Not yet".into(),
    })
    .await
    .unwrap();
    let now = ReviewSend::Draft { id: "a".into() };
    assert_eq!(desk.send_what(HEAD, now).await, None);
    {
        let site = world.site();
        assert_eq!(site.published()[0].comments.len(), 1);
        assert_eq!(site.published()[0].body, "");
    }
    let review = desk.review();
    assert_eq!(review.drafts.len(), 1);
    assert_eq!(review.summary, "Not yet");
    // A save of the sent one that arrives late doesn't bring it back.
    desk.comment("a", 13, 13, "Now").await;
    assert!(desk.review().draft("a").is_none());
}

#[tokio::test(start_paused = true)]
async fn a_review_changed_elsewhere_is_shown_before_it_is_sent() {
    let world = World::new();
    let desk = world.engine();
    desk.comment("a", 13, 13, "Overflows").await;
    let revision = desk.review().revision;
    desk.comment("b", 14, 14, "Added on another computer").await;
    let what = ReviewSend::Review {
        verdict: ReviewVerdict::Approve,
        revision,
    };
    assert_eq!(
        desk.send_what(HEAD, what).await,
        Some(ReviewProblemKind::Changed)
    );
    assert!(world.site().writes.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_review_started_on_github_can_be_continued_here() {
    let world = World::new();
    let thread = |id: &str, line: u64, first: &str, state: &str| {
        json!({
            "id": id, "path": "src/sum.rs", "line": line, "diffSide": "RIGHT",
            "comments": {
                "pageInfo": { "hasNextPage": false, "endCursor": null },
                "nodes": [{ "id": first, "body": format!("From {first}"), "state": state, "viewerDidAuthor": true }],
            },
        })
    };
    let mut answered = thread("T1", 12, "old", "SUBMITTED");
    let reply =
        json!({ "id": "c2", "body": "From c2", "state": "PENDING", "viewerDidAuthor": true });
    answered["comments"]["nodes"]
        .as_array_mut()
        .unwrap()
        .push(reply);
    world.site().reviews.push(Review {
        id: "theirs".into(),
        body: "Half done".into(),
        comments: vec![thread("T2", 13, "c1", "PENDING"), answered],
        ..Default::default()
    });
    let desk = world.engine();
    desk.refresh().await;
    assert_eq!(desk.review().started_on_github, Some(2));
    desk.comment("mine", 14, 14, "Written here").await;
    assert_eq!(
        desk.send(ReviewVerdict::Comment).await,
        Some(ReviewProblemKind::StartedOnGithub)
    );
    assert_eq!(world.site().pending().len(), 1, "it isn't touched");

    // Interrupted before GitHub let go of it, then asked again.
    world.fault(Step::Delete, Fault::LostBefore);
    for expected in [Some(ReviewProblemKind::Offline), None] {
        let reply = desk
            .call(methods::IMPORT_PULL_REQUEST_REVIEW, json!({}))
            .await;
        assert_eq!(reply.unwrap().problem.map(|p| p.kind), expected);
    }
    let review = desk.review();
    assert_eq!(review.started_on_github, None);
    assert_eq!(review.summary, "Half done");
    let ids: Vec<_> = review.drafts.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(ids, ["mine", "c1", "c2"]);
    assert_eq!(desk.line("c1"), Some((13, 13)));
    assert!(review.reply("T1").is_some());
    assert_eq!(desk.send(ReviewVerdict::Comment).await, None);
    assert_eq!(world.site().published()[0].comments.len(), 3);
}

#[tokio::test(start_paused = true)]
async fn viewed_files_are_shared_with_github_both_ways() {
    let world = World::new();
    world.site().viewed.insert("src/old.rs".into(), "DISMISSED");
    let desk = world.engine();
    desk.refresh().await;
    let files = |desk: &Desk| desk.review().files.unwrap();
    assert_eq!(files(&desk)["src/old.rs"], FileViewed::Changed);
    let mark = |viewed: bool| {
        desk.call(
            methods::SET_PULL_REQUEST_FILES_VIEWED,
            json!({ "paths": ["src/sum.rs"], "viewed": viewed }),
        )
    };
    assert_eq!(mark(true).await.unwrap().problem, None);
    assert_eq!(files(&desk)["src/sum.rs"], FileViewed::Viewed);
    assert_eq!(world.site().viewed["src/sum.rs"], "VIEWED");
    // Unticked on GitHub.
    world.site().viewed.remove("src/sum.rs");
    desk.refresh().await;
    assert!(!files(&desk).contains_key("src/sum.rs"));
    world.fault(Step::Mark, Fault::RateLimited);
    assert_eq!(
        mark(true).await.unwrap().problem.unwrap().kind,
        ReviewProblemKind::RateLimited
    );
    assert!(!files(&desk).contains_key("src/sum.rs"));
}

#[tokio::test(start_paused = true)]
async fn a_thread_is_resolved_and_reopened() {
    let world = World::new();
    let desk = world.engine();
    for resolved in [true, false] {
        let params = json!({ "threadId": "T1", "resolved": resolved });
        let reply = desk.call(methods::SET_REVIEW_THREAD_RESOLVED, params).await;
        assert_eq!(reply.unwrap().problem, None);
        assert_eq!(world.site().resolved["T1"], resolved);
    }
}

#[tokio::test(start_paused = true)]
async fn watching_reads_the_pull_request_and_stops_with_the_last_watcher() {
    let world = World::new();
    let desk = world.engine();
    let mut updates = desk.work.subscribe(URL).unwrap();
    let access = updates.wait_for(|review| review.access.is_some()).await;
    assert_eq!(access.unwrap().url, URL);
    drop(updates);
    while *desk.open.followed.lock().unwrap() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
