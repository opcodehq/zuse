//! What GitHub is asked and told about reviews. Every failure says whether
//! GitHub certainly did nothing, because a write that may have arrived must
//! not be repeated.
use super::super::*;
use crate::github_http::NoReply;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use zuse_protocol::{
    code_review::FindingSide,
    pull_request_review::{
        FileViewed, ReviewAccess, ReviewBlock, ReviewProblem, ReviewProblemKind, ReviewVerdict,
    },
};

/// GitHub lists at most 3,000 files of a pull request, 100 at a time.
const FILE_PAGES: usize = 30;
/// Comments put in one request. Each is a write of its own on GitHub, and all
/// of them have to finish within one request's time.
const WRITES_PER_REQUEST: usize = 20;

const CONTEXT_QUERY: &str = "query($owner:String!,$name:String!,$number:Int!,$after:String) { viewer { login } repository(owner:$owner,name:$name) { isArchived viewerPermission pullRequest(number:$number) { id headRefOid baseRefOid locked viewerDidAuthor reviews(first:5,states:[PENDING]) { nodes { id body viewerDidAuthor comments { totalCount } } } files(first:100,after:$after) { pageInfo { hasNextPage endCursor } nodes { path viewerViewedState } } } } }";
const REVIEW_QUERY: &str =
    "query($id:ID!) { node(id:$id) { ... on PullRequestReview { state url } } }";
const START_REVIEW: &str = "mutation($pull:ID!,$head:GitObjectID!) { addPullRequestReview(input:{pullRequestId:$pull,commitOID:$head}) { pullRequestReview { id } } }";
const DELETE_REVIEW: &str = "mutation($id:ID!) { deletePullRequestReview(input:{pullRequestReviewId:$id}) { pullRequestReview { id } } }";
const SUBMIT_REVIEW: &str = "mutation($id:ID!,$event:PullRequestReviewEvent!,$body:String) { submitPullRequestReview(input:{pullRequestReviewId:$id,event:$event,body:$body}) { pullRequestReview { url } } }";
const RESOLVE_THREAD: &str =
    "mutation($id:ID!) { resolveReviewThread(input:{threadId:$id}) { thread { isResolved } } }";
const REOPEN_THREAD: &str =
    "mutation($id:ID!) { unresolveReviewThread(input:{threadId:$id}) { thread { isResolved } } }";

/// Why a request to GitHub didn't work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Failure {
    /// GitHub certainly didn't do it.
    Not(ReviewProblem),
    /// It may have: the connection broke, or GitHub's answer made no sense.
    Unknown,
}

impl Failure {
    pub fn new(kind: ReviewProblemKind) -> Self {
        Self::Not(problem(kind))
    }

    /// How to say it when it doesn't matter whether GitHub got the request.
    pub fn problem(self) -> ReviewProblem {
        match self {
            Self::Not(problem) => problem,
            Self::Unknown => problem(ReviewProblemKind::Offline),
        }
    }
}

pub(super) fn problem(kind: ReviewProblemKind) -> ReviewProblem {
    ReviewProblem { kind, detail: None }
}

/// One pull request, as the signed-in account sees it.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Context {
    pub id: String,
    pub head: String,
    pub base: String,
    pub access: ReviewAccess,
    pub files: BTreeMap<String, FileViewed>,
    /// The review this account has started on GitHub and not sent.
    pub pending: Option<Pending>,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Pending {
    pub id: String,
    pub body: String,
    pub comments: u32,
}

impl Pending {
    /// One without anything in it was never a person's work: a request to
    /// start a review whose answer got lost leaves one behind.
    pub fn empty(&self) -> bool {
        self.comments == 0 && self.body.trim().is_empty()
    }
}

/// A comment to put in a review that isn't sent yet.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Comment {
    Lines {
        body: String,
        path: String,
        side: FindingSide,
        start: u32,
        line: u32,
    },
    Reply {
        body: String,
        thread: String,
    },
}

/// Where a review is on GitHub.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum ReviewState {
    Pending,
    Sent { url: String },
    Gone,
}

struct Answer {
    data: Value,
    /// GitHub's refusals, each with the part of the request it is about.
    errors: Vec<(Option<String>, ReviewProblem)>,
    /// What a classic token was allowed to do; other sign-ins don't say.
    scopes: Option<String>,
}

impl Answer {
    /// For a request with one thing to do.
    fn whole(self) -> Result<Value, Failure> {
        match self.errors.into_iter().next() {
            Some((_, problem)) => Err(Failure::Not(problem)),
            None => Ok(self.data),
        }
    }
}

impl GitHubCli {
    async fn review_api(&self, query: &str, variables: Value) -> Result<Answer, Failure> {
        let payload = json!({ "query": query, "variables": variables });
        match self.direct_http() {
            Some(client) => {
                let reply = client
                    .graphql_reply(&payload)
                    .await
                    .map_err(|why| match why {
                        NoReply::SignedOut => Failure::new(ReviewProblemKind::SignedOut),
                        NoReply::RateLimited => Failure::new(ReviewProblemKind::RateLimited),
                        NoReply::Offline => Failure::new(ReviewProblemKind::Offline),
                        NoReply::Lost => Failure::Unknown,
                    })?;
                read_answer(reply.body.as_bytes(), reply.status, reply.scopes)
            }
            None => self.review_through_gh(&payload).await,
        }
    }

    /// Where GitHub is only reached through a managed `gh`.
    async fn review_through_gh(&self, payload: &Value) -> Result<Answer, Failure> {
        let output = self
            .runner
            .run(ProcessRequest {
                args: ["api", "graphql", "--input", "-"].map(str::to_owned).into(),
                stdin: Some(payload.to_string().into_bytes()),
                ..github_request()
            })
            .await
            .map_err(|error| match error {
                ProcessRunError::Authentication | ProcessRunError::Spawn(_) => {
                    Failure::new(ReviewProblemKind::SignedOut)
                }
                ProcessRunError::Timeout | ProcessRunError::Io => Failure::Unknown,
            })?;
        let said = String::from_utf8_lossy(&output.stderr);
        let status = said
            .split_once("(HTTP ")
            .and_then(|(_, rest)| rest.get(..3)?.parse().ok());
        let answer = read_answer(&output.stdout, status.unwrap_or(200), None);
        if answer.is_ok() {
            return answer;
        }
        match classify_github_failure(&output.stderr) {
            ChangeRequestError::RateLimited => Err(Failure::new(ReviewProblemKind::RateLimited)),
            ChangeRequestError::Authentication => Err(Failure::new(ReviewProblemKind::SignedOut)),
            // The name didn't even resolve, so nothing was sent.
            _ if said.contains("error connecting to") => {
                Err(Failure::new(ReviewProblemKind::Offline))
            }
            _ => answer,
        }
    }

    /// Everything about reviewing `url` that GitHub decides.
    pub(super) async fn review_context(&self, url: &str) -> Result<Context, Failure> {
        let (owner, name, number) =
            parse_pr_url_parts(url).ok_or(Failure::new(ReviewProblemKind::Refused))?;
        let mut context: Option<Context> = None;
        let mut after = Value::Null;
        for _ in 0..FILE_PAGES {
            let answer = self
                .review_api(
                    CONTEXT_QUERY,
                    json!({ "owner": owner, "name": name, "number": number, "after": after }),
                )
                .await?;
            let scopes = answer.scopes.clone();
            let data = answer.whole().map_err(|failure| match failure {
                // The pull request itself, which is no comment's fault.
                Failure::Not(problem) if problem.kind == ReviewProblemKind::Misplaced => {
                    Failure::Not(ReviewProblem {
                        kind: ReviewProblemKind::NotAllowed,
                        ..problem
                    })
                }
                failure => failure,
            })?;
            let pull = &data["repository"]["pullRequest"];
            let page = read_context(&data, scopes.as_deref()).ok_or(Failure::Unknown)?;
            match &mut context {
                // Files of two different commits don't go together.
                Some(first) if first.head != page.head => return Err(Failure::Unknown),
                Some(first) => first.files.extend(page.files),
                None => context = Some(page),
            }
            let info = &pull["files"]["pageInfo"];
            if info["hasNextPage"] != true {
                break;
            }
            after = info["endCursor"].clone();
        }
        context.ok_or(Failure::Unknown)
    }

    /// Start a review only its author can see, and return its id.
    pub(super) async fn start_review(&self, pull: &str, head: &str) -> Result<String, Failure> {
        let data = self
            .review_api(START_REVIEW, json!({ "pull": pull, "head": head }))
            .await?
            .whole()?;
        data["addPullRequestReview"]["pullRequestReview"]["id"]
            .as_str()
            .map(str::to_owned)
            .ok_or(Failure::Unknown)
    }

    /// Put comments in a review that isn't sent yet. Returns the positions of
    /// those that have no place in the pull request anymore.
    pub(super) async fn fill_review(
        &self,
        review: &str,
        comments: &[Comment],
    ) -> Result<Vec<usize>, Failure> {
        let mut misplaced = Vec::new();
        for (chunk_ix, chunk) in comments.chunks(WRITES_PER_REQUEST).enumerate() {
            let (query, variables) = fill_mutation(review, chunk);
            let answer = self.review_api(&query, variables).await?;
            for ix in 0..chunk.len() {
                let field = format!("c{ix}");
                // GitHub answers a line outside the diff with nothing at all,
                // and a deleted thread with an error.
                let placed = !answer.data[&field]["placed"].is_null();
                let error = answer
                    .errors
                    .iter()
                    .find(|(part, _)| part.as_ref() == Some(&field));
                match error {
                    Some((_, problem)) if problem.kind != ReviewProblemKind::Misplaced => {
                        return Err(Failure::Not(problem.clone()));
                    }
                    None if placed => {}
                    _ => misplaced.push(chunk_ix * WRITES_PER_REQUEST + ix),
                }
            }
        }
        Ok(misplaced)
    }

    /// Make a review visible to everyone, and return its link.
    pub(super) async fn submit_review(
        &self,
        review: &str,
        verdict: ReviewVerdict,
        summary: &str,
    ) -> Result<String, Failure> {
        let event = match verdict {
            ReviewVerdict::Comment => "COMMENT",
            ReviewVerdict::Approve => "APPROVE",
            ReviewVerdict::RequestChanges => "REQUEST_CHANGES",
        };
        let body = Some(summary).filter(|summary| !summary.trim().is_empty());
        let data = self
            .review_api(
                SUBMIT_REVIEW,
                json!({ "id": review, "event": event, "body": body }),
            )
            .await?
            .whole()?;
        data["submitPullRequestReview"]["pullRequestReview"]["url"]
            .as_str()
            .map(str::to_owned)
            .ok_or(Failure::Unknown)
    }

    pub(super) async fn delete_review(&self, review: &str) -> Result<(), Failure> {
        self.review_api(DELETE_REVIEW, json!({ "id": review }))
            .await?
            .whole()
            .map(drop)
    }

    pub(super) async fn review_state(&self, review: &str) -> Result<ReviewState, Failure> {
        let answer = self
            .review_api(REVIEW_QUERY, json!({ "id": review }))
            .await?;
        let node = &answer.data["node"];
        match node["state"].as_str() {
            Some("PENDING") => Ok(ReviewState::Pending),
            Some(_) => Ok(ReviewState::Sent {
                url: node["url"].as_str().unwrap_or_default().to_owned(),
            }),
            None => match answer.errors.into_iter().next() {
                Some((_, problem)) if problem.kind != ReviewProblemKind::Misplaced => {
                    Err(Failure::Not(problem))
                }
                _ => Ok(ReviewState::Gone),
            },
        }
    }

    pub(super) async fn resolve_thread(&self, id: &str, resolved: bool) -> Result<(), Failure> {
        let query = if resolved {
            RESOLVE_THREAD
        } else {
            REOPEN_THREAD
        };
        self.review_api(query, json!({ "id": id }))
            .await?
            .whole()
            .map(drop)
    }

    pub(super) async fn mark_files(
        &self,
        pull: &str,
        paths: &[String],
        viewed: bool,
    ) -> Result<(), Failure> {
        let action = if viewed {
            "markFileAsViewed"
        } else {
            "unmarkFileAsViewed"
        };
        for chunk in paths.chunks(WRITES_PER_REQUEST) {
            let mut variables = Map::from_iter([("pull".to_owned(), json!(pull))]);
            let (mut inputs, mut fields) = (String::new(), String::new());
            for (ix, path) in chunk.iter().enumerate() {
                variables.insert(format!("p{ix}"), json!(path));
                inputs += &format!(",$p{ix}:String!");
                fields += &format!(
                    " f{ix}: {action}(input:{{pullRequestId:$pull,path:$p{ix}}}) {{ clientMutationId }}"
                );
            }
            self.review_api(
                &format!("mutation($pull:ID!{inputs}) {{{fields} }}"),
                variables.into(),
            )
            .await?
            .whole()?;
        }
        Ok(())
    }
}

fn fill_mutation(review: &str, comments: &[Comment]) -> (String, Value) {
    let mut variables = Map::new();
    let (mut inputs, mut fields) = (Vec::new(), String::new());
    for (ix, comment) in comments.iter().enumerate() {
        let (kind, action, input, placed) = match comment {
            Comment::Reply { body, thread } => (
                "AddPullRequestReviewThreadReplyInput",
                "addPullRequestReviewThreadReply",
                json!({
                    "pullRequestReviewId": review,
                    "pullRequestReviewThreadId": thread,
                    "body": body,
                }),
                "comment",
            ),
            Comment::Lines {
                body,
                path,
                side,
                start,
                line,
            } => {
                let side = match side {
                    FindingSide::Old => "LEFT",
                    FindingSide::New => "RIGHT",
                };
                let mut input = json!({
                    "pullRequestReviewId": review,
                    "path": path,
                    "side": side,
                    "line": line,
                    "body": body,
                });
                // GitHub refuses a range of one line.
                if start < line {
                    input["startLine"] = json!(start);
                    input["startSide"] = json!(side);
                }
                (
                    "AddPullRequestReviewThreadInput",
                    "addPullRequestReviewThread",
                    input,
                    "thread",
                )
            }
        };
        variables.insert(format!("i{ix}"), input);
        inputs.push(format!("$i{ix}:{kind}!"));
        fields += &format!(" c{ix}: {action}(input:$i{ix}) {{ placed: {placed} {{ id }} }}");
    }
    (
        format!("mutation({}) {{{fields} }}", inputs.join(",")),
        variables.into(),
    )
}

fn read_context(data: &Value, scopes: Option<&str>) -> Option<Context> {
    let repository = &data["repository"];
    let pull = &repository["pullRequest"];
    let head = pull["headRefOid"].as_str()?.to_owned();
    let own = pull["viewerDidAuthor"] == true;
    // GitHub locks conversations to people who can write to the repository.
    let writes = matches!(
        repository["viewerPermission"].as_str(),
        Some("ADMIN" | "MAINTAIN" | "WRITE")
    );
    let read_only = scopes.is_some_and(|scopes| {
        !scopes
            .split(',')
            .map(str::trim)
            .any(|scope| matches!(scope, "" | "repo" | "public_repo"))
    });
    let blocked = if repository["isArchived"] == true {
        Some(ReviewBlock::Archived)
    } else if read_only {
        Some(ReviewBlock::ReadOnlySignIn)
    } else if pull["locked"] == true && !writes {
        Some(ReviewBlock::Locked)
    } else {
        None
    };
    let files = pull["files"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|file| {
            let viewed = match file["viewerViewedState"].as_str()? {
                "VIEWED" => FileViewed::Viewed,
                "DISMISSED" => FileViewed::Changed,
                _ => return None,
            };
            Some((file["path"].as_str()?.to_owned(), viewed))
        })
        .collect();
    let pending = pull["reviews"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|review| review["viewerDidAuthor"] == true)
        .and_then(|review| {
            Some(Pending {
                id: review["id"].as_str()?.to_owned(),
                body: review["body"].as_str().unwrap_or_default().to_owned(),
                comments: review["comments"]["totalCount"].as_u64()? as u32,
            })
        });
    Some(Context {
        id: pull["id"].as_str()?.to_owned(),
        head,
        base: pull["baseRefOid"].as_str().unwrap_or_default().to_owned(),
        access: ReviewAccess {
            login: data["viewer"]["login"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            blocked,
            verdict_blocked: own.then_some(ReviewBlock::OwnPullRequest),
        },
        files,
        pending,
    })
}

fn read_answer(body: &[u8], status: u16, scopes: Option<String>) -> Result<Answer, Failure> {
    // A proxy's error page, or a server that failed midway, says nothing about
    // what GitHub did.
    let value = serde_json::from_slice::<Value>(body)
        .ok()
        .filter(|value| status < 500 && !gave_up(value))
        .ok_or(Failure::Unknown)?;
    let errors = value["errors"].as_array().map_or(&[][..], Vec::as_slice);
    if status < 300 && value["data"].is_object() {
        return Ok(Answer {
            data: value["data"].clone(),
            errors: errors.iter().map(refusal).collect(),
            scopes,
        });
    }
    match errors.first() {
        Some(error) => Err(Failure::Not(refusal(error).1)),
        None if value["message"].is_string() => Err(Failure::Not(refusal(&value).1)),
        None => Err(Failure::Unknown),
    }
}

fn gave_up(value: &Value) -> bool {
    let errors = value["errors"].as_array().into_iter().flatten();
    errors
        .filter_map(|error| error["message"].as_str())
        .any(|message| {
            message.starts_with("Something went wrong") || message.starts_with("Internal")
        })
}

fn refusal(error: &Value) -> (Option<String>, ReviewProblem) {
    let message = error["message"].as_str().unwrap_or_default();
    let lower = message.to_ascii_lowercase();
    let kind = match error["type"].as_str().unwrap_or_default() {
        "RATE_LIMITED" => ReviewProblemKind::RateLimited,
        "NOT_FOUND" => ReviewProblemKind::Misplaced,
        "FORBIDDEN" | "INSUFFICIENT_SCOPES" => ReviewProblemKind::NotAllowed,
        _ if lower.contains("rate limit") => ReviewProblemKind::RateLimited,
        _ if lower.contains("resource not accessible") || lower.contains("required scopes") => {
            ReviewProblemKind::NotAllowed
        }
        _ if lower.contains("bad credentials") => ReviewProblemKind::SignedOut,
        _ => ReviewProblemKind::Refused,
    };
    let part = error["path"][0].as_str().map(str::to_owned);
    let detail = (!message.is_empty()).then(|| github_refusal(message.as_bytes()));
    (part, ReviewProblem { kind, detail })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_answer_from_github_says_nothing_happened() {
        let read = |status, body: &str| read_answer(body.as_bytes(), status, None).map(drop);
        assert_eq!(read(200, r#"{"data":{}}"#), Ok(()));
        for (status, body) in [
            (502, "<html>"),
            (502, r#"{"message":"Server Error"}"#),
            (200, r#"{"data":{"#),
            (
                200,
                r#"{"data":{},"errors":[{"message":"Something went wrong"}]}"#,
            ),
        ] {
            assert_eq!(read(status, body), Err(Failure::Unknown), "{status} {body}");
        }
        let refused = read(
            403,
            r#"{"message":"Resource not accessible by integration"}"#,
        );
        assert!(matches!(
            refused,
            Err(Failure::Not(why)) if why.kind == ReviewProblemKind::NotAllowed
        ));
    }

    #[test]
    fn a_classic_token_without_access_to_repositories_cant_review() {
        let data = json!({ "repository": { "pullRequest": { "id": "PR", "headRefOid": "1" } } });
        let blocked = |scopes| read_context(&data, scopes).unwrap().access.blocked;
        assert_eq!(
            blocked(Some("gist, read:org")),
            Some(ReviewBlock::ReadOnlySignIn)
        );
        assert_eq!(blocked(Some("gist, repo")), None);
        assert_eq!(blocked(None), None);
    }

    #[test]
    fn a_range_of_one_line_is_sent_as_a_line() {
        let lines = |start| Comment::Lines {
            body: "b".into(),
            path: "a.rs".into(),
            side: FindingSide::New,
            start,
            line: 4,
        };
        let (_, variables) = fill_mutation("R", &[lines(4), lines(2)]);
        assert!(variables["i0"].get("startLine").is_none());
        assert_eq!(variables["i1"]["startLine"], 2);
        assert_eq!(variables["i1"]["startSide"], "RIGHT");
    }
}
