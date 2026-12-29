//! Reviews against a [`github`] that things happen to.
mod github;

use super::*;
use github::{Fault, GitHub, Review, Site, Step};
use serde_json::json;
use zuse_protocol::{
    code_review::FindingSide,
    pull_request_review::{ReviewSend, ReviewVerdict},
};

const URL: &str = "https://github.com/acme/app/pull/7";
const HEAD: &str = "1111111111111111111111111111111111111111";
const NEXT: &str = "2222222222222222222222222222222222222222";
const BASE: &str = "0000000000000000000000000000000000000000";

struct World {
    github: Arc<GitHub>,
    dir: tempfile::TempDir,
}

impl World {
    fn new() -> Self {
        let site = Site::new(HEAD, BASE, diff("aa", 10, SUM));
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
            misplaced: false,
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

#[tokio::test(start_paused = true)]
async fn text_for_a_comment_that_is_gone_is_not_called_saved() {
    let world = World::new();
    let desk = world.engine();
    desk.comment("a", 13, 13, "Overflows").await;
    desk.edit(ReviewEdit::Remove { id: "a".into() })
        .await
        .unwrap();
    let more = ReviewEdit::Text {
        id: "a".into(),
        body: "Overflows, and here is why".into(),
    };
    assert!(desk.edit(more).await.is_err());
    assert!(desk.review().drafts.is_empty());
}

#[tokio::test(start_paused = true)]
async fn text_without_a_place_is_kept_and_never_sent() {
    let world = World::new();
    let desk = world.engine();
    // The line exists, but it isn't the one this was written about.
    desk.edit(ReviewEdit::Comment {
        id: "a".into(),
        body: "Overflows".into(),
        path: "src/sum.rs".into(),
        side: FindingSide::New,
        start_line: 13,
        line: 13,
        head_ref_oid: HEAD.into(),
        base_ref_oid: BASE.into(),
        misplaced: true,
    })
    .await
    .unwrap();
    desk.refresh().await;
    world.push(NEXT, diff("bb", 30, SUM));
    desk.refresh().await;
    let review = desk.review();
    assert!(review.drafts[0].misplaced);
    assert_eq!(review.drafts[0].body, "Overflows");
    let now = ReviewSend::Draft { id: "a".into() };
    assert_eq!(
        desk.send_what(NEXT, now).await,
        Some(ReviewProblemKind::Misplaced)
    );
    assert!(world.site().writes.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_single_reply_waits_for_the_new_commits_to_be_seen_too() {
    let world = World::new();
    let desk = world.engine();
    desk.edit(ReviewEdit::Reply {
        id: "a".into(),
        thread_id: "T1".into(),
        body: "Agreed".into(),
    })
    .await
    .unwrap();
    world.push(NEXT, diff("bb", 30, SUM));
    let now = || ReviewSend::Draft { id: "a".into() };
    assert_eq!(
        desk.send_what(HEAD, now()).await,
        Some(ReviewProblemKind::NewCommits)
    );
    assert!(world.site().writes.is_empty());
    assert_eq!(desk.send_what(NEXT, now()).await, None);
    assert_eq!(world.site().published().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_comment_waits_until_the_changes_against_a_new_base_are_read() {
    let world = World::new();
    let desk = world.engine();
    desk.comment("a", 13, 13, "Overflows").await;
    let changes = {
        let mut site = world.site();
        site.base = NEXT.into();
        site.diffs.remove(HEAD).unwrap()
    };
    assert_eq!(
        desk.send(ReviewVerdict::Comment).await,
        Some(ReviewProblemKind::Offline)
    );
    assert!(world.site().writes.is_empty());
    world.site().diffs.insert(HEAD.into(), changes);
    // A diff that couldn't be read isn't asked for again right away, except
    // by an engine that just started.
    let desk = world.engine();
    assert_eq!(desk.send(ReviewVerdict::Comment).await, None);
    assert_eq!(world.site().published().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_late_answer_does_not_end_the_send_that_came_after_it() {
    let world = World::new();
    let closing = world.engine();
    closing.comment("a", 13, 13, "First").await;
    world.fault(Step::Submit, Fault::Late(Duration::from_secs(60)));
    let first = closing.send(ReviewVerdict::Comment);
    let second = async {
        // Another engine takes over, finds the first review on GitHub, and
        // sends the next one while the first answer is still on its way.
        tokio::time::sleep(Duration::from_secs(10)).await;
        let desk = world.engine();
        desk.refresh().await;
        assert!(desk.review().drafts.is_empty());
        desk.comment("b", 14, 14, "Second").await;
        world.fault(Step::Start, Fault::Late(Duration::from_secs(120)));
        let answer = desk.send(ReviewVerdict::Comment);
        let look = async {
            tokio::time::sleep(Duration::from_secs(90)).await;
            let review = desk.review();
            assert_eq!(review.drafts.len(), 1, "the first answer took it");
            assert!(review.sending.is_some());
        };
        tokio::join!(answer, look).0
    };
    let (first, second) = tokio::join!(first, second);
    assert_eq!((first, second), (None, None));
    let site = world.site();
    let sent: Vec<_> = site.published().iter().map(|r| r.comments.len()).collect();
    assert_eq!(sent, [1, 1]);
    assert_eq!(site.published()[1].comments[0]["body"], "Second");
}

#[tokio::test(start_paused = true)]
async fn a_change_on_github_while_a_review_is_brought_here_comes_along() {
    let world = World::new();
    let pending = |body: &str| {
        json!({
            "id": "T1", "path": "src/sum.rs", "line": 13, "diffSide": "RIGHT",
            "comments": {
                "pageInfo": { "hasNextPage": false, "endCursor": null },
                "nodes": [{ "id": "c1", "body": body, "state": "PENDING", "viewerDidAuthor": true }],
            },
        })
    };
    world.site().reviews.push(Review {
        id: "theirs".into(),
        comments: vec![pending("Overflows")],
        ..Default::default()
    });
    world.site().meanwhile = Some(|site| {
        let comment = &mut site.reviews[0].comments[0]["comments"]["nodes"][0];
        comment["body"] = json!("Overflows with many items");
    });
    let desk = world.engine();
    let import = || desk.call(methods::IMPORT_PULL_REQUEST_REVIEW, json!({}));
    world.fault(Step::Delete, Fault::LostBefore);
    assert!(import().await.unwrap().problem.is_some());
    assert_eq!(desk.review().drafts[0].body, "Overflows with many items");

    // Deleted here before the second try: it doesn't come back.
    desk.edit(ReviewEdit::Remove { id: "c1".into() })
        .await
        .unwrap();
    assert_eq!(import().await.unwrap().problem, None);
    assert!(desk.review().drafts.is_empty());
    assert!(world.site().reviews.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_change_is_seen_under_every_spelling_of_the_address() {
    let world = World::new();
    let desk = world.engine();
    let github = &desk.work.inner.github;
    let read = |url: &str| {
        (
            format!("detail:{url}"),
            std::time::Instant::now(),
            Ok(json!({})),
        )
    };
    github.pr_cache.lock().await.entries.extend([
        read("https://github.com/Acme/App/pull/7"),
        read("https://github.com/acme/other/pull/7"),
    ]);
    let params = json!({ "threadId": "T1", "resolved": true });
    desk.call(methods::SET_REVIEW_THREAD_RESOLVED, params)
        .await
        .unwrap();
    let cache = github.pr_cache.lock().await;
    let kept: Vec<_> = cache.entries.iter().map(|entry| entry.0.as_str()).collect();
    assert_eq!(kept, ["detail:https://github.com/acme/other/pull/7"]);
}
