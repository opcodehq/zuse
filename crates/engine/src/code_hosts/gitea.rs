//! The API Gitea and Forgejo share (v1), Codeberg included.
use futures::future::try_join3;
use reqwest::Method;
use serde_json::{Value, json};
use zuse_protocol::change_request_assessment::ChangeRequestCi;
use zuse_protocol::*;

use super::address::Target;
use super::hosted::*;
use super::http::{Failure, Http, encode};
use super::*;

const DRAFT: [&str; 2] = ["WIP:", "[WIP]"];

pub(super) struct Gitea {
    pub(super) http: Http,
    pub(super) viewer: String,
}

type Answer<T> = std::result::Result<T, Failure>;

fn repo(repository: &str) -> String {
    format!("/repos/{repository}")
}

fn request(target: &Target) -> String {
    format!("{}/pulls/{}", repo(&target.repository), target.number)
}

fn actor(user: &Value) -> ChangeRequestActor {
    ChangeRequestActor {
        login: string(&user["login"]),
        avatar_url: user["avatar_url"].as_str().map(str::to_owned),
    }
}

fn state(pr: &Value) -> ChangeRequestState {
    // An issue search nests what a pull request has at its top.
    if pr["merged"] == true || pr["pull_request"]["merged"] == true {
        ChangeRequestState::Merged
    } else if pr["state"] == "closed" {
        ChangeRequestState::Closed
    } else {
        ChangeRequestState::Open
    }
}

fn is_draft(pr: &Value) -> bool {
    pr["draft"] == true || pr["pull_request"]["draft"] == true
}

fn title(pr: &Value) -> String {
    let title = pr["title"].as_str().unwrap_or_default();
    if is_draft(pr) {
        undrafted(title, &DRAFT).into()
    } else {
        title.into()
    }
}

/// The source branch. After it is deleted only the label still names it.
fn head_branch(pr: &Value) -> String {
    let name = pr["head"]["ref"].as_str().unwrap_or_default();
    if name.starts_with("refs/pull/") {
        let label = pr["head"]["label"].as_str().unwrap_or(name);
        label
            .split_once(':')
            .map_or(label, |(_, branch)| branch)
            .to_owned()
    } else {
        name.to_owned()
    }
}

fn check(status: &Value) -> ChangeRequestCheck {
    let state = status["status"]
        .as_str()
        .or(status["state"].as_str())
        .unwrap_or_default();
    let (progress, conclusion) = match state {
        "success" => ("COMPLETED", "SUCCESS"),
        "failure" | "error" => ("COMPLETED", "FAILURE"),
        "warning" => ("COMPLETED", "NEUTRAL"),
        "skipped" => ("COMPLETED", "SKIPPED"),
        _ => ("IN_PROGRESS", ""),
    };
    ChangeRequestCheck {
        name: string(&status["context"]),
        status: progress.into(),
        conclusion: conclusion.into(),
        started_at: string(&status["created_at"]),
        completed_at: if conclusion.is_empty() {
            String::new()
        } else {
            string(&status["updated_at"])
        },
        details_url: string(&status["target_url"]),
        ..Default::default()
    }
}

fn comment(value: &Value) -> ChangeRequestComment {
    ChangeRequestComment {
        id: value["id"].to_string(),
        url: string(&value["html_url"]),
        author: actor(&value["user"]),
        body: string(&value["body"]),
        created_at: string(&value["created_at"]),
        diff_hunk: string(&value["diff_hunk"]),
        ..Default::default()
    }
}

/// Comments on one line form a thread, across the reviews that hold them.
fn threads(comments: &[Value]) -> Vec<ChangeRequestReviewThread> {
    let mut threads: Vec<ChangeRequestReviewThread> = Vec::new();
    for value in comments {
        // Which side has the line: zero on the other one.
        let new = value["position"].as_u64().filter(|line| *line > 0);
        let old = value["original_position"].as_u64().filter(|line| *line > 0);
        let path = string(&value["path"]);
        let side = if new.is_some() { "RIGHT" } else { "LEFT" };
        let line = new.or(old);
        let mut mapped = comment(value);
        if let Some(thread) = threads
            .iter_mut()
            .find(|t| t.path == path && t.original_line == line && t.diff_side == side)
        {
            mapped.reply_to = thread
                .comments
                .first()
                .map(|first| ChangeRequestCommentReference {
                    id: first.id.clone(),
                });
            thread.is_resolved |= value["resolver"].is_object();
            thread.comments.push(mapped);
            continue;
        }
        threads.push(ChangeRequestReviewThread {
            id: value["id"].to_string(),
            is_resolved: value["resolver"].is_object(),
            path,
            line,
            original_line: line,
            diff_side: side.into(),
            comments: vec![mapped],
            ..Default::default()
        });
    }
    threads
}

impl Gitea {
    async fn pages(&self, path: &str, pages: usize) -> Answer<Vec<Value>> {
        self.http.list(path, "limit", 50, pages).await
    }

    async fn patch(&self, target: &Target, body: Value) -> Answer<()> {
        self.http
            .send(Method::PATCH, &request(target), Some(&body))
            .await?;
        Ok(())
    }

    /// Submitted reviews, and the comments they left on the diff.
    async fn reviews(&self, target: &Target) -> Answer<(Vec<Value>, Vec<Value>)> {
        let path = format!("{}/reviews", request(target));
        let reviews = self.pages(&path, 3).await?;
        let inline = reviews
            .iter()
            .filter(|review| review["comments_count"].as_u64().unwrap_or(0) > 0)
            .map(|review| format!("{path}/{}/comments", review["id"]))
            .map(|path| async move { self.http.get(&path).await });
        let mut comments = Vec::new();
        for found in futures::future::try_join_all(inline).await? {
            if let Value::Array(found) = found {
                comments.extend(found);
            }
        }
        comments.sort_by(|a, b| time(&a["created_at"]).cmp(&time(&b["created_at"])));
        Ok((reviews, comments))
    }

    fn item(&self, pr: &Value) -> ChangeRequestListItem {
        let requested = pr["requested_reviewers"].as_array().map(|people| {
            people
                .iter()
                .any(|user| user["login"] == self.viewer.as_str())
        });
        ChangeRequestListItem {
            provider: String::new(),
            author: actor(&pr["user"]),
            repository: String::new(),
            head_ref_oid: string(&pr["head"]["sha"]),
            ci: Default::default(),
            viewer_did_author: None,
            viewer_review_requested: requested,
            number: pr["number"].as_u64().unwrap_or_default(),
            title: title(pr),
            url: String::new(),
            state: state(pr),
            is_draft: is_draft(pr),
            review_decision: Default::default(),
            additions: pr["additions"].as_u64().unwrap_or_default(),
            deletions: pr["deletions"].as_u64().unwrap_or_default(),
            mergeability: mergeability(pr),
            created_at: time(&pr["created_at"]),
            updated_at: time(&pr["updated_at"]),
        }
    }
}

fn mergeability(pr: &Value) -> ChangeRequestMergeability {
    // `false` also covers drafts and blocked branches, which aren't conflicts.
    match pr["mergeable"].as_bool() {
        Some(true) => ChangeRequestMergeability::Mergeable,
        Some(false) if state(pr) == ChangeRequestState::Open && !is_draft(pr) => {
            ChangeRequestMergeability::Conflicting
        }
        _ => ChangeRequestMergeability::Unknown,
    }
}

#[async_trait]
impl HostApi for Gitea {
    async fn viewer(&self) -> Answer<String> {
        let user = self.http.get("/user").await?;
        user["login"]
            .as_str()
            .map(str::to_owned)
            .ok_or(ChangeRequestError::Decode.into())
    }

    async fn detail(&self, target: &Target) -> Answer<ChangeRequestDetail> {
        let path = request(target);
        let pr = self.http.get(&path).await?;
        let head = string(&pr["head"]["sha"]);
        let comments = format!(
            "{}/issues/{}/comments",
            repo(&target.repository),
            target.number
        );
        let status = format!(
            "{}/commits/{}/status",
            repo(&target.repository),
            encode(&head)
        );
        let (files, commits) = (format!("{path}/files"), format!("{path}/commits"));
        let ((comments, (reviews, inline), status), (files, commits)) = futures::try_join!(
            try_join3(self.http.get(&comments), self.reviews(target), async {
                optional(self.http.get(&status).await)
            }),
            futures::future::try_join(async { optional(self.pages(&files, 6).await) }, async {
                optional(self.pages(&commits, 4).await)
            },),
        )?;
        let mut decisions: Vec<(String, &str)> = Vec::new();
        let reviews: Vec<_> = reviews
            .iter()
            .filter_map(|review| {
                let state = match review["state"].as_str() {
                    Some("APPROVED") => "APPROVED",
                    Some("REQUEST_CHANGES") => "CHANGES_REQUESTED",
                    Some("COMMENT") => "COMMENTED",
                    // Unsubmitted, or only a request for one.
                    _ => return None,
                };
                let state = if review["dismissed"] == true {
                    "DISMISSED"
                } else {
                    state
                };
                let author = actor(&review["user"]);
                if state != "COMMENTED" {
                    decisions.retain(|(login, _)| *login != author.login);
                    decisions.push((author.login.clone(), state));
                }
                Some(ChangeRequestComment {
                    state: state.into(),
                    submitted_at: string(&review["submitted_at"]),
                    created_at: String::new(),
                    ..comment(review)
                })
            })
            .collect();
        let decided = |wanted: &str| decisions.iter().any(|(_, state)| *state == wanted);
        let decision = if decided("CHANGES_REQUESTED") {
            "CHANGES_REQUESTED"
        } else if decided("APPROVED") {
            "APPROVED"
        } else if pr["requested_reviewers"]
            .as_array()
            .is_some_and(|people| !people.is_empty())
        {
            "REVIEW_REQUIRED"
        } else {
            ""
        };
        let checks: Option<Vec<_>> = status.map(|status| {
            status["statuses"]
                .as_array()
                .into_iter()
                .flatten()
                .map(check)
                .collect()
        });
        let item = self.item(&pr);
        let files: Vec<_> = files
            .unwrap_or_default()
            .iter()
            .map(|file| ChangeRequestFile {
                path: string(&file["filename"]),
                additions: file["additions"].as_u64().unwrap_or_default(),
                deletions: file["deletions"].as_u64().unwrap_or_default(),
            })
            .collect();
        Ok(ChangeRequestDetail {
            title: item.title,
            body: string(&pr["body"]),
            author: item.author,
            base_ref_name: string(&pr["base"]["ref"]),
            base_ref_oid: string(&pr["base"]["sha"]),
            head_ref_name: head_branch(&pr),
            head_ref_oid: head,
            head_repository: pr["head"]["repo"]["full_name"].as_str().map(|name| {
                ChangeRequestHeadRepository {
                    name_with_owner: name.into(),
                }
            }),
            ci: checks
                .as_deref()
                .map(ChangeRequestCi::from_checks)
                .unwrap_or_default(),
            viewer_review_requested: item.viewer_review_requested,
            state: match item.state {
                ChangeRequestState::Merged => "MERGED",
                ChangeRequestState::Closed => "CLOSED",
                ChangeRequestState::Open => "OPEN",
            }
            .into(),
            is_draft: item.is_draft,
            review_decision: decision.into(),
            mergeable: match item.mergeability {
                ChangeRequestMergeability::Mergeable => "MERGEABLE",
                ChangeRequestMergeability::Conflicting => "CONFLICTING",
                ChangeRequestMergeability::Unknown => "UNKNOWN",
            }
            .into(),
            additions: files.iter().map(|file| file.additions).sum(),
            deletions: files.iter().map(|file| file.deletions).sum(),
            comments: comments
                .as_array()
                .into_iter()
                .flatten()
                .map(comment)
                .collect(),
            reviews,
            review_threads: Some(threads(&inline)),
            files,
            status_check_rollup: checks.unwrap_or_default(),
            commits: commits.map(|commits| {
                commits
                    .iter()
                    // The newest comes first.
                    .rev()
                    .map(|commit| ChangeRequestCommit {
                        oid: string(&commit["sha"]),
                        message_headline: commit["commit"]["message"]
                            .as_str()
                            .and_then(|message| message.lines().next())
                            .unwrap_or_default()
                            .into(),
                        authored_date: string(&commit["commit"]["author"]["date"]),
                        committed_date: string(&commit["commit"]["committer"]["date"]),
                        authors: vec![ChangeRequestCommitAuthor {
                            login: commit["author"]["login"].as_str().map(str::to_owned),
                            name: commit["commit"]["author"]["name"]
                                .as_str()
                                .map(str::to_owned),
                        }],
                        additions: commit["stats"]["additions"].as_u64(),
                        deletions: commit["stats"]["deletions"].as_u64(),
                    })
                    .collect()
            }),
            ..Default::default()
        })
    }

    async fn diff(&self, target: &Target, revisions: Option<(&str, &str)>) -> Answer<String> {
        // There is no diff of two commits, only of the request as it is now.
        if let Some((head, _)) = revisions {
            let pr = self.http.get(&request(target)).await?;
            if pr["head"]["sha"] != head {
                return Err(ChangeRequestError::CommandFailed.into());
            }
        }
        self.http.text(&format!("{}.diff", request(target))).await
    }

    async fn commit_diff(&self, repository: &str, oid: &str) -> Answer<String> {
        self.http
            .text(&format!("{}/git/commits/{oid}.diff", repo(repository)))
            .await
    }

    async fn comment(&self, target: &Target, body: &str) -> Answer<ChangeRequestComment> {
        let posted = self
            .http
            .send(
                Method::POST,
                &format!(
                    "{}/issues/{}/comments",
                    repo(&target.repository),
                    target.number
                ),
                Some(&json!({ "body": body })),
            )
            .await?
            .json()?;
        Ok(comment(&posted))
    }

    async fn update(
        &self,
        target: &Target,
        update: ChangeRequestUpdate,
        head: Option<&str>,
    ) -> Answer<()> {
        use ChangeRequestUpdate as Update;
        let titled = |title: &str, draft: bool| {
            if draft {
                format!("WIP: {title}")
            } else {
                title.to_owned()
            }
        };
        match update {
            Update::Merge { method } => {
                let mut body = json!({
                    "Do": match method {
                        ChangeRequestMergeMethod::Squash => "squash",
                        ChangeRequestMergeMethod::Merge => "merge",
                        ChangeRequestMergeMethod::Rebase => "rebase",
                    },
                });
                if let Some(head) = head {
                    body["head_commit_id"] = head.into();
                }
                let path = format!("{}/merge", request(target));
                match self.http.send(Method::POST, &path, Some(&body)).await {
                    Ok(_) => Ok(()),
                    Err(Failure::Refused(409, _)) => Err(refused(HEAD_MOVED)),
                    Err(Failure::Refused(405, reason)) if reason.is_empty() => Err(refused(
                        "This pull request can't be merged yet, or the repository doesn't allow this method.",
                    )),
                    Err(failure) => Err(failure),
                }
            }
            Update::EnableAutoMerge { .. } | Update::DisableAutoMerge => {
                Err(refused("Auto-merge isn't available for Gitea in Zuse."))
            }
            Update::Close => self.patch(target, json!({ "state": "closed" })).await,
            Update::Reopen => self.patch(target, json!({ "state": "open" })).await,
            Update::MarkReady | Update::MarkDraft => {
                let pr = self.http.get(&request(target)).await?;
                let title = titled(&title(&pr), update == Update::MarkDraft);
                self.patch(target, json!({ "title": title })).await
            }
            Update::Edit { title, body } => {
                let pr = self.http.get(&request(target)).await?;
                let title = titled(&title, is_draft(&pr));
                self.patch(target, json!({ "title": title, "body": body }))
                    .await
            }
            Update::AddReviewers { reviewers } => {
                self.http
                    .send(
                        Method::POST,
                        &format!("{}/requested_reviewers", request(target)),
                        Some(&json!({ "reviewers": reviewers })),
                    )
                    .await?;
                Ok(())
            }
        }
    }

    async fn list(
        &self,
        repository: &str,
        filter: ChangeRequestFilter,
        page: u32,
    ) -> Answer<Listed> {
        let path = match filter {
            // Only the issue list filters by author.
            ChangeRequestFilter::Authored => format!(
                "{}/issues?type=pulls&state=open&created_by={}&limit=50&page={page}",
                repo(repository),
                encode(&self.viewer)
            ),
            ChangeRequestFilter::AllStates => format!(
                "{}/pulls?state=all&sort=recentupdate&limit=50&page={page}",
                repo(repository)
            ),
            ChangeRequestFilter::Merged => format!(
                "{}/pulls?state=closed&sort=recentupdate&limit=50&page={page}",
                repo(repository)
            ),
            ChangeRequestFilter::All | ChangeRequestFilter::Reviewing => format!(
                "{}/pulls?state=open&sort=recentupdate&limit=50&page={page}",
                repo(repository)
            ),
        };
        let reply = self.http.send(Method::GET, &path, None).await?;
        let found = reply.json()?;
        let found = found.as_array().ok_or(ChangeRequestError::Decode)?;
        let mut items: Vec<_> = found.iter().map(|pr| self.item(pr)).collect();
        // The server can't filter by these, so a page may come back short and
        // its total counts more than it shows.
        let filtered = match filter {
            ChangeRequestFilter::Merged => {
                items.retain(|item| item.state == ChangeRequestState::Merged);
                true
            }
            ChangeRequestFilter::Reviewing => {
                items.retain(|item| item.viewer_review_requested == Some(true));
                true
            }
            _ => false,
        };
        items.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        Ok(Listed {
            items,
            total: reply.count("x-total-count").filter(|_| !filtered),
            more: found.len() == 50,
        })
    }

    async fn find(&self, repository: &str, branch: &str) -> Answer<(Vec<Found>, String)> {
        let source = self.http.get(&repo(repository)).await?;
        let parent = source["parent"]["full_name"].as_str();
        let mut found = Vec::new();
        for into in parent.into_iter().chain([repository]) {
            // No filter by branch: the most recently updated ones are searched.
            let requests = self
                .pages(
                    &format!("{}/pulls?state=all&sort=recentupdate", repo(into)),
                    4,
                )
                .await;
            // A fork's parent may not be visible to this sign-in.
            for pr in optional(requests)?.unwrap_or_default() {
                let from = pr["head"]["repo"]["full_name"].as_str();
                // A deleted fork leaves no repository; the branch then isn't here.
                if head_branch(&pr) != branch
                    || !from.is_some_and(|name| name.eq_ignore_ascii_case(repository))
                {
                    continue;
                }
                let number = pr["number"].as_u64().unwrap_or_default();
                found.push(Found {
                    target: Target {
                        repository: into.into(),
                        number,
                    },
                    summary: ChangeRequestSummary {
                        provider: String::new(),
                        number,
                        title: title(&pr),
                        url: String::new(),
                        state: state(&pr),
                        base_ref: string(&pr["base"]["ref"]),
                        head_ref: branch.into(),
                        is_draft: is_draft(&pr),
                        review_decision: Default::default(),
                    },
                });
            }
        }
        Ok((found, string(&source["default_branch"])))
    }

    async fn create(&self, request: &NewPullRequest<'_>) -> Answer<Target> {
        let source = self.http.get(&repo(request.head_repository)).await?;
        let branch = self
            .http
            .get(&format!(
                "{}/branches/{}",
                repo(request.head_repository),
                encode(request.head_branch)
            ))
            .await;
        if optional(branch)?.is_none_or(|branch| branch["commit"]["id"] != request.head_sha) {
            return Err(not_pushed("Gitea"));
        }
        let repository = request
            .base_repository
            .or(source["parent"]["full_name"].as_str())
            .unwrap_or(request.head_repository);
        let same = repository.eq_ignore_ascii_case(request.head_repository);
        let base = if !request.base.trim().is_empty() {
            request.base.to_owned()
        } else if same {
            string(&source["default_branch"])
        } else {
            string(&self.http.get(&repo(repository)).await?["default_branch"])
        };
        let owner = request
            .head_repository
            .split('/')
            .next()
            .unwrap_or_default();
        let created = self
            .http
            .send(
                Method::POST,
                &format!("{}/pulls", repo(repository)),
                Some(&json!({
                    "base": base,
                    "head": if same {
                        request.head_branch.to_owned()
                    } else {
                        format!("{owner}:{}", request.head_branch)
                    },
                    "title": if request.draft {
                        format!("WIP: {}", undrafted(request.title, &DRAFT))
                    } else {
                        request.title.to_owned()
                    },
                    "body": request.body,
                })),
            )
            .await?
            .json()?;
        Ok(Target {
            repository: repository.to_owned(),
            number: created["number"]
                .as_u64()
                .ok_or(ChangeRequestError::Decode)?,
        })
    }

    /// Its status links name a job by position, not by the id a log needs.
    async fn log(&self, _: &Target, _: &ChangeRequestCheck) -> Answer<Option<String>> {
        Ok(None)
    }
}
