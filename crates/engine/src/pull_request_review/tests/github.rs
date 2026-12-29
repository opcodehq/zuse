//! A GitHub that keeps what it is told, and can lose the answer, refuse, take
//! its time, or stop working at any step.
use super::super::*;
use super::URL;
use crate::source_control::{ProcessOutput, ProcessRequest, ProcessRunError, ProcessRunner};
use async_trait::async_trait;
use serde_json::json;
use std::collections::{BTreeMap, VecDeque};

/// Which request something happens to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Step {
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
pub(super) enum Fault {
    /// The request never arrived.
    LostBefore,
    /// GitHub did it, and the answer was lost.
    LostAfter,
    /// GitHub did it, and the answer takes this long.
    Late(Duration),
    RateLimited,
    /// A server error in the middle of it.
    GaveUp,
    Refused(&'static str),
}

#[derive(Clone, Debug, Default)]
pub(super) struct Review {
    pub(super) id: String,
    /// Absent until it is published.
    pub(super) event: Option<String>,
    pub(super) body: String,
    pub(super) commit: String,
    pub(super) comments: Vec<Value>,
}

pub(super) struct Site {
    pub(super) head: String,
    pub(super) base: String,
    pub(super) diffs: HashMap<String, String>,
    pub(super) reviews: Vec<Review>,
    pub(super) created: usize,
    pub(super) faults: VecDeque<(Step, Fault)>,
    pub(super) writes: Vec<Step>,
    pub(super) own: bool,
    pub(super) archived: bool,
    pub(super) locked: bool,
    pub(super) permission: &'static str,
    pub(super) scopes: Option<&'static str>,
    pub(super) viewed: BTreeMap<String, &'static str>,
    pub(super) resolved: BTreeMap<String, bool>,
    /// Lines GitHub doesn't take a comment on, whatever the diff says.
    pub(super) closed_lines: Vec<u64>,
    /// How long the answer being given takes.
    late: Duration,
    /// Happens on GitHub while the changes are being read.
    pub(super) meanwhile: Option<fn(&mut Site)>,
}

impl Site {
    pub(super) fn new(head: &str, base: &str, diff: String) -> Self {
        Self {
            head: head.into(),
            base: base.into(),
            diffs: [(head.into(), diff)].into(),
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
            late: Duration::ZERO,
            meanwhile: None,
        }
    }

    pub(super) fn published(&self) -> Vec<&Review> {
        self.reviews.iter().filter(|r| r.event.is_some()).collect()
    }

    pub(super) fn pending(&self) -> Vec<&Review> {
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
                        "id": "PR", "headRefOid": self.head, "baseRefOid": self.base,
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

pub(super) struct GitHub(pub(super) Mutex<Site>);

impl GitHub {
    pub(super) fn site(&self) -> MutexGuard<'_, Site> {
        self.0.lock().unwrap()
    }
}

pub(super) fn output(body: Value, scopes: Option<&str>) -> ProcessOutput {
    let scopes = scopes.map_or_else(String::new, |s| format!("X-Oauth-Scopes: {s}\r\n"));
    ProcessOutput {
        success: body["errors"].is_null(),
        stdout: format!("HTTP/2.0 200 OK\r\n{scopes}\r\n{body}").into_bytes(),
        stderr: Vec::new(),
        stdout_truncated: false,
    }
}

pub(super) fn failure(stderr: &str) -> ProcessOutput {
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
        let answer = self.answer(request);
        let late = std::mem::take(&mut self.site().late);
        tokio::time::sleep(late).await;
        answer
    }
}

impl GitHub {
    fn answer(&self, request: ProcessRequest) -> Result<ProcessOutput, ProcessRunError> {
        let mut site = self.site();
        if let Some(range) = request
            .args
            .iter()
            .find_map(|arg| arg.split("/compare/").nth(1))
        {
            let head = range.split("...").nth(1).unwrap();
            if let Some(change) = site.meanwhile.take() {
                change(&mut site);
            }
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
            Some(Fault::Late(time)) => site.late = time,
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

pub(super) fn failure_with(stdout: &str) -> ProcessOutput {
    ProcessOutput {
        stdout: stdout.as_bytes().to_vec(),
        ..failure("")
    }
}
