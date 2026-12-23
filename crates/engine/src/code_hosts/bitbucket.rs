//! Bitbucket Cloud's REST API 2.0.
use futures::future::try_join3;
use reqwest::Method;
use serde_json::{Value, json};
use zuse_protocol::change_request_assessment::ChangeRequestCi;
use zuse_protocol::*;

use super::address::Target;
use super::hosted::*;
use super::http::{Failure, Http, encode};
use super::*;

pub(super) struct Bitbucket {
    pub(super) http: Http,
    /// Empty for a token that belongs to no person.
    pub(super) viewer: String,
}

type Answer<T> = std::result::Result<T, Failure>;

fn repo(repository: &str) -> String {
    format!("/repositories/{repository}")
}

fn request(target: &Target) -> String {
    format!(
        "{}/pullrequests/{}",
        repo(&target.repository),
        target.number
    )
}

/// Bitbucket has no logins; the nickname is what people mention.
fn login(user: &Value) -> String {
    user["nickname"]
        .as_str()
        .or(user["display_name"].as_str())
        .unwrap_or_default()
        .to_owned()
}

fn actor(user: &Value) -> ChangeRequestActor {
    ChangeRequestActor {
        login: login(user),
        avatar_url: user["links"]["avatar"]["href"].as_str().map(str::to_owned),
    }
}

fn state(pr: &Value) -> ChangeRequestState {
    match pr["state"].as_str() {
        Some("MERGED") => ChangeRequestState::Merged,
        Some("DECLINED" | "SUPERSEDED") => ChangeRequestState::Closed,
        _ => ChangeRequestState::Open,
    }
}

fn check(status: &Value) -> ChangeRequestCheck {
    let (progress, conclusion) = match status["state"].as_str() {
        Some("SUCCESSFUL") => ("COMPLETED", "SUCCESS"),
        Some("FAILED") => ("COMPLETED", "FAILURE"),
        Some("STOPPED") => ("COMPLETED", "CANCELLED"),
        Some("INPROGRESS") => ("IN_PROGRESS", ""),
        // A state added later must not hold a request back for ever.
        _ => ("COMPLETED", "NEUTRAL"),
    };
    ChangeRequestCheck {
        name: status["name"]
            .as_str()
            .or(status["key"].as_str())
            .unwrap_or("Build")
            .into(),
        status: progress.into(),
        conclusion: conclusion.into(),
        started_at: string(&status["created_on"]),
        completed_at: if conclusion.is_empty() {
            String::new()
        } else {
            string(&status["updated_on"])
        },
        details_url: string(&status["url"]),
        ..Default::default()
    }
}

/// Splits comments into the conversation and threads on the diff.
fn conversation(comments: &[Value]) -> (Vec<ChangeRequestComment>, Vec<ChangeRequestReviewThread>) {
    let mut plain = Vec::new();
    let mut threads: Vec<(u64, ChangeRequestReviewThread)> = Vec::new();
    let parent = |id: u64| {
        comments
            .iter()
            .find(|comment| comment["id"].as_u64() == Some(id))
            .and_then(|comment| comment["parent"]["id"].as_u64())
    };
    for comment in comments {
        let Some(id) = comment["id"].as_u64() else {
            continue;
        };
        // Bounded, so a malformed chain can't loop.
        let mut root = id;
        for _ in 0..100 {
            match parent(root) {
                Some(above) => root = above,
                None => break,
            }
        }
        let mapped = ChangeRequestComment {
            id: id.to_string(),
            url: string(&comment["links"]["html"]["href"]),
            reply_to: comment["parent"]["id"]
                .as_u64()
                .map(|id| ChangeRequestCommentReference { id: id.to_string() }),
            author: actor(&comment["user"]),
            body: string(&comment["content"]["raw"]),
            created_at: string(&comment["created_on"]),
            ..Default::default()
        };
        let gone = comment["deleted"] == true
            || comment["pending"] == true
            || mapped.body.trim().is_empty();
        if let Some((_, thread)) = threads.iter_mut().find(|(id, _)| *id == root) {
            if !gone {
                thread.comments.push(mapped);
            }
            continue;
        }
        let inline = &comment["inline"];
        if !inline.is_object() {
            if !gone {
                plain.push(mapped);
            }
            continue;
        }
        let new = inline["to"].as_u64();
        let old = inline["from"].as_u64();
        let start = inline["start_to"]
            .as_u64()
            .or(inline["start_from"].as_u64());
        let outdated = inline["outdated"] == true;
        let line = new.or(old);
        threads.push((
            root,
            ChangeRequestReviewThread {
                id: root.to_string(),
                is_resolved: comment["resolution"].is_object(),
                is_outdated: outdated,
                path: string(&inline["path"]),
                line: line.filter(|_| !outdated),
                start_line: start.filter(|_| !outdated),
                original_line: line,
                original_start_line: start,
                diff_side: if new.is_none() && old.is_some() {
                    "LEFT"
                } else {
                    "RIGHT"
                }
                .into(),
                comments: if gone { Vec::new() } else { vec![mapped] },
                ..Default::default()
            },
        ));
    }
    let threads = threads
        .into_iter()
        .map(|(_, thread)| thread)
        .filter(|thread| !thread.comments.is_empty())
        .collect();
    (plain, threads)
}

fn decision(pr: &Value) -> ChangeRequestReviewDecision {
    let said = |state: &str| {
        pr["participants"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|participant| participant["state"] == state)
    };
    if said("changes_requested") {
        ChangeRequestReviewDecision::ChangesRequested
    } else if said("approved") {
        ChangeRequestReviewDecision::Approved
    } else {
        Default::default()
    }
}

/// A name in Bitbucket's filter language.
fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

impl Bitbucket {
    /// Every `values` item, up to `pages` pages of 50.
    async fn values(&self, path: &str, pages: u32) -> Answer<Vec<Value>> {
        let join = if path.contains('?') { '&' } else { '?' };
        let mut items = Vec::new();
        for page in 1..=pages {
            let mut found = self
                .http
                .get(&format!("{path}{join}pagelen=50&page={page}"))
                .await?;
            let more = found["next"].is_string();
            match found["values"].take() {
                Value::Array(values) => items.extend(values),
                _ => return Err(ChangeRequestError::Decode.into()),
            }
            if !more {
                break;
            }
        }
        Ok(items)
    }

    fn requested(&self, reviewers: &[Value]) -> bool {
        !self.viewer.is_empty() && reviewers.iter().any(|user| login(user) == self.viewer)
    }

    /// Pull requests carry twelve characters of each commit.
    async fn full_hash(&self, end: &Value, fallback: &str) -> Answer<String> {
        let hash = string(&end["commit"]["hash"]);
        if hash.len() == 40 || hash.is_empty() {
            return Ok(hash);
        }
        let repository = end["repository"]["full_name"].as_str().unwrap_or(fallback);
        let commit = self
            .http
            .get(&format!("{}/commit/{}", repo(repository), encode(&hash)))
            .await;
        Ok(optional(commit)?.map_or(hash, |commit| string(&commit["hash"])))
    }

    async fn put(&self, target: &Target, body: Value) -> Answer<()> {
        self.http
            .send(Method::PUT, &request(target), Some(&body))
            .await?;
        Ok(())
    }

    /// The signed-in person's id, which filters need. `None` for repository,
    /// project and workspace access tokens.
    async fn viewer_id(&self) -> Answer<Option<String>> {
        Ok(optional(self.http.get("/user").await)?.map(|user| string(&user["uuid"])))
    }
}

#[async_trait]
impl HostApi for Bitbucket {
    async fn viewer(&self) -> Answer<String> {
        match self.http.get("/user").await {
            Ok(user) => Some(login(&user))
                .filter(|login| !login.is_empty())
                .ok_or(ChangeRequestError::Decode.into()),
            // An access token belongs to a repository, project or workspace.
            // It is accepted, but there is no person behind it.
            Err(Failure::Refused(403, _)) => Ok(String::new()),
            Err(failure) => Err(failure),
        }
    }

    async fn stamp(&self, target: &Target) -> Answer<Value> {
        let path = request(target);
        let statuses = format!("{path}/statuses");
        let (pr, statuses) = futures::try_join!(self.http.get(&path), async {
            optional(self.values(&statuses, 1).await)
        })?;
        let ends = ["source", "destination"]
            .map(|end| json!([pr[end]["commit"]["hash"], pr[end]["branch"]["name"]]));
        Ok(json!([
            picked(
                &pr,
                &[
                    "updated_on",
                    "title",
                    "description",
                    "state",
                    "draft",
                    "comment_count",
                    "task_count",
                ],
            ),
            ends,
            each(&pr["participants"], &["state", "participated_on"]),
            each(
                &Value::Array(statuses.unwrap_or_default()),
                &["key", "state", "updated_on"],
            ),
        ]))
    }

    /// Bitbucket allows about a thousand requests an hour, for everything this
    /// account does there.
    fn pace(&self, checks_running: bool) -> std::time::Duration {
        std::time::Duration::from_secs(if checks_running { 30 } else { 120 })
    }

    async fn detail(&self, target: &Target) -> Answer<ChangeRequestDetail> {
        let path = request(target);
        let pr = self.http.get(&path).await?;
        let open = state(&pr) == ChangeRequestState::Open;
        let conflicts = format!("{path}/conflicts");
        let (comments, statuses, commits) = (
            format!("{path}/comments"),
            format!("{path}/statuses"),
            format!("{path}/commits"),
        );
        let diffstat = format!("{path}/diffstat");
        let ((comments, statuses, commits), (files, head, base), conflicts) = futures::try_join!(
            try_join3(
                self.values(&comments, 10),
                async { optional(self.values(&statuses, 2).await) },
                async { optional(self.values(&commits, 3).await) },
            ),
            try_join3(
                async { optional(self.values(&diffstat, 6).await) },
                self.full_hash(&pr["source"], &target.repository),
                self.full_hash(&pr["destination"], &target.repository),
            ),
            async {
                if open {
                    optional(self.http.get(&conflicts).await)
                } else {
                    Ok(None)
                }
            },
        )?;
        let (comments, threads) = conversation(&comments);
        let participants = || pr["participants"].as_array().into_iter().flatten();
        let requested = pr["reviewers"]
            .as_array()
            .map(|people| self.requested(people));
        let reviews: Vec<_> = participants()
            .filter_map(|participant| {
                let state = match participant["state"].as_str() {
                    Some("approved") => "APPROVED",
                    Some("changes_requested") => "CHANGES_REQUESTED",
                    _ => return None,
                };
                Some(ChangeRequestComment {
                    id: format!("{}-{state}", string(&participant["user"]["uuid"])),
                    author: actor(&participant["user"]),
                    state: state.into(),
                    submitted_at: string(&participant["participated_on"]),
                    ..Default::default()
                })
            })
            .collect();
        let decision = decision(&pr);
        let listed = conflicts.as_ref().and_then(|found| {
            let found = found["values"].as_array().or(found.as_array())?;
            Some(!found.is_empty())
        });
        let conflicts = listed.or(files.as_ref().map(|files| {
            files.iter().any(|file| {
                file["status"]
                    .as_str()
                    .is_some_and(|status| status.contains("conflict"))
            })
        }));
        let files: Vec<_> = files
            .unwrap_or_default()
            .iter()
            .map(|file| ChangeRequestFile {
                path: file["new"]["path"]
                    .as_str()
                    .or(file["old"]["path"].as_str())
                    .unwrap_or_default()
                    .into(),
                additions: file["lines_added"].as_u64().unwrap_or_default(),
                deletions: file["lines_removed"].as_u64().unwrap_or_default(),
            })
            .collect();
        let checks: Option<Vec<_>> = statuses.map(|all| all.iter().map(check).collect());
        Ok(ChangeRequestDetail {
            title: string(&pr["title"]),
            body: string(&pr["description"]),
            author: actor(&pr["author"]),
            base_ref_name: string(&pr["destination"]["branch"]["name"]),
            base_ref_oid: base,
            head_ref_name: string(&pr["source"]["branch"]["name"]),
            head_ref_oid: head,
            head_repository: pr["source"]["repository"]["full_name"]
                .as_str()
                .map(|name| ChangeRequestHeadRepository {
                    name_with_owner: name.into(),
                }),
            ci: checks
                .as_deref()
                .map(ChangeRequestCi::from_checks)
                .unwrap_or_default(),
            state: match state(&pr) {
                ChangeRequestState::Merged => "MERGED",
                ChangeRequestState::Closed => "CLOSED",
                ChangeRequestState::Open => "OPEN",
            }
            .into(),
            is_draft: pr["draft"] == true,
            viewer_review_requested: requested,
            review_decision: match decision {
                ChangeRequestReviewDecision::ChangesRequested => "CHANGES_REQUESTED",
                ChangeRequestReviewDecision::Approved => "APPROVED",
                _ => "",
            }
            .into(),
            mergeable: match conflicts {
                Some(true) => "CONFLICTING",
                Some(false) if open => "MERGEABLE",
                _ => "UNKNOWN",
            }
            .into(),
            additions: files.iter().map(|file| file.additions).sum(),
            deletions: files.iter().map(|file| file.deletions).sum(),
            comments,
            reviews,
            review_threads: Some(threads),
            files,
            status_check_rollup: checks.unwrap_or_default(),
            commits: commits.map(|commits| {
                commits
                    .iter()
                    // Bitbucket lists the newest first.
                    .rev()
                    .map(|commit| ChangeRequestCommit {
                        oid: string(&commit["hash"]),
                        message_headline: commit["message"]
                            .as_str()
                            .and_then(|message| message.lines().next())
                            .unwrap_or_default()
                            .into(),
                        authored_date: string(&commit["date"]),
                        committed_date: string(&commit["date"]),
                        authors: vec![ChangeRequestCommitAuthor {
                            login: None,
                            name: commit["author"]["user"]["display_name"]
                                .as_str()
                                .or(commit["author"]["raw"].as_str())
                                .map(str::to_owned),
                        }],
                        additions: None,
                        deletions: None,
                    })
                    .collect()
            }),
            ..Default::default()
        })
    }

    async fn diff(&self, target: &Target, revisions: Option<(&str, &str)>) -> Answer<String> {
        if let Some((head, base)) = revisions {
            // Bitbucket names the changed side first. A fork's commits aren't
            // in this repository, and then the request's own diff is right.
            let path = format!(
                "{}/diff/{head}..{base}?topic=true",
                repo(&target.repository)
            );
            if let Some(diff) = optional(self.http.text(&path).await)? {
                return Ok(diff);
            }
        }
        self.http.text(&format!("{}/diff", request(target))).await
    }

    async fn commit_diff(&self, repository: &str, oid: &str) -> Answer<String> {
        self.http
            .text(&format!("{}/diff/{oid}", repo(repository)))
            .await
    }

    async fn comment(&self, target: &Target, body: &str) -> Answer<ChangeRequestComment> {
        let comment = self
            .http
            .send(
                Method::POST,
                &format!("{}/comments", request(target)),
                Some(&json!({ "content": { "raw": body } })),
            )
            .await?
            .json()?;
        let (mut comments, _) = conversation(&[comment]);
        comments.pop().ok_or(ChangeRequestError::Decode.into())
    }

    async fn update(
        &self,
        target: &Target,
        update: ChangeRequestUpdate,
        head: Option<&str>,
    ) -> Answer<()> {
        use ChangeRequestUpdate as Update;
        match update {
            Update::Merge { method } => {
                let strategy = match method {
                    ChangeRequestMergeMethod::Squash => "squash",
                    ChangeRequestMergeMethod::Merge => "merge_commit",
                    ChangeRequestMergeMethod::Rebase => "rebase_fast_forward",
                };
                // The merge call takes no commit to match, so the head is
                // compared just before it.
                if let Some(head) = head {
                    let pr = self.http.get(&request(target)).await?;
                    let now = string(&pr["source"]["commit"]["hash"]);
                    if now.is_empty() || !head.starts_with(&now) {
                        return Err(refused(HEAD_MOVED));
                    }
                }
                self.http
                    .send(
                        Method::POST,
                        &format!("{}/merge", request(target)),
                        Some(&json!({ "merge_strategy": strategy })),
                    )
                    .await?;
                Ok(())
            }
            Update::Close => {
                self.http
                    .send(Method::POST, &format!("{}/decline", request(target)), None)
                    .await?;
                Ok(())
            }
            Update::Reopen => Err(refused("Bitbucket can't reopen a declined pull request.")),
            Update::EnableAutoMerge { .. } | Update::DisableAutoMerge => {
                Err(refused("Bitbucket can't merge automatically."))
            }
            Update::Edit { title, body } => {
                self.put(target, json!({ "title": title, "description": body }))
                    .await
            }
            Update::MarkReady | Update::MarkDraft => {
                let pr = self.http.get(&request(target)).await?;
                self.put(
                    target,
                    json!({ "title": pr["title"], "draft": update == Update::MarkDraft }),
                )
                .await
            }
            Update::AddReviewers { reviewers } => {
                let pr = self.http.get(&request(target)).await?;
                let mut ids: Vec<Value> = pr["reviewers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|user| json!({ "uuid": user["uuid"] }))
                    .collect();
                let workspace = target.repository.split('/').next().unwrap_or_default();
                // Members can't be searched by name, only listed.
                let members = self
                    .values(&format!("/workspaces/{workspace}/members"), 20)
                    .await?;
                for reviewer in reviewers {
                    let named = |user: &Value| {
                        ["nickname", "display_name", "account_id"]
                            .iter()
                            .any(|key| {
                                user[*key]
                                    .as_str()
                                    .is_some_and(|name| name.eq_ignore_ascii_case(&reviewer))
                            })
                    };
                    let id = members
                        .iter()
                        .map(|member| &member["user"])
                        .find(|user| named(user))
                        .map(|user| user["uuid"].clone());
                    let Some(id) = id else {
                        return Err(refused(format!(
                            "{reviewer} isn't a member of this Bitbucket workspace."
                        )));
                    };
                    let id = json!({ "uuid": id });
                    if !ids.contains(&id) {
                        ids.push(id);
                    }
                }
                self.put(target, json!({ "title": pr["title"], "reviewers": ids }))
                    .await
            }
        }
    }

    async fn list(
        &self,
        repository: &str,
        filter: ChangeRequestFilter,
        page: u32,
    ) -> Answer<Listed> {
        let relation = match filter {
            ChangeRequestFilter::Authored => Some("author.uuid"),
            ChangeRequestFilter::Reviewing => Some("reviewers.uuid"),
            _ => None,
        };
        let mut query = match filter {
            ChangeRequestFilter::Merged => "state=MERGED",
            ChangeRequestFilter::AllStates => {
                "state=OPEN&state=MERGED&state=DECLINED&state=SUPERSEDED"
            }
            _ => "state=OPEN",
        }
        .to_owned();
        if let Some(relation) = relation {
            let Some(viewer) = self.viewer_id().await? else {
                return Ok(Listed {
                    items: Vec::new(),
                    total: Some(0),
                    more: false,
                });
            };
            query.push_str(&format!(
                "&q={}",
                encode(&format!("{relation}={}", quoted(&viewer)))
            ));
        }
        let found = self
            .http
            .get(&format!(
                // The list leaves these out unless asked.
                "{}/pullrequests?{query}&sort=-updated_on&pagelen=50&page={page}\
                 &fields=%2Bvalues.reviewers,%2Bvalues.participants",
                repo(repository)
            ))
            .await?;
        let items = found["values"]
            .as_array()
            .ok_or(ChangeRequestError::Decode)?
            .iter()
            .map(|pr| ChangeRequestListItem {
                provider: String::new(),
                author: actor(&pr["author"]),
                repository: String::new(),
                head_ref_oid: String::new(),
                ci: Default::default(),
                viewer_did_author: None,
                viewer_review_requested: if filter == ChangeRequestFilter::Reviewing {
                    Some(true)
                } else {
                    pr["reviewers"]
                        .as_array()
                        .map(|people| self.requested(people))
                },
                number: pr["id"].as_u64().unwrap_or_default(),
                title: string(&pr["title"]),
                url: String::new(),
                state: state(pr),
                is_draft: pr["draft"] == true,
                review_decision: decision(pr),
                additions: 0,
                deletions: 0,
                mergeability: ChangeRequestMergeability::Unknown,
                created_at: time(&pr["created_on"]),
                updated_at: time(&pr["updated_on"]),
            })
            .collect();
        Ok(Listed {
            items,
            total: found["size"].as_u64(),
            more: found["next"].is_string(),
        })
    }

    async fn find(&self, repository: &str, branch: &str) -> Answer<(Vec<Found>, String)> {
        let source = self.http.get(&repo(repository)).await?;
        let parent = source["parent"]["full_name"].as_str();
        let filter = encode(&format!("source.branch.name={}", quoted(branch)));
        let mut found = Vec::new();
        for into in parent.into_iter().chain([repository]) {
            let requests = self
                .http
                .get(&format!(
                    "{}/pullrequests?state=OPEN&state=MERGED&state=DECLINED&state=SUPERSEDED&q={filter}&sort=-updated_on&pagelen=20",
                    repo(into)
                ))
                .await;
            // A fork's parent may not be visible to this sign-in.
            let requests = optional(requests)?.unwrap_or_default();
            found.extend(
                requests["values"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|pr| {
                        pr["source"]["repository"]["full_name"]
                            .as_str()
                            .is_some_and(|name| name.eq_ignore_ascii_case(repository))
                    })
                    .map(|pr| {
                        let number = pr["id"].as_u64().unwrap_or_default();
                        Found {
                            target: Target {
                                repository: into.into(),
                                number,
                            },
                            summary: ChangeRequestSummary {
                                provider: String::new(),
                                number,
                                title: string(&pr["title"]),
                                url: String::new(),
                                state: state(pr),
                                base_ref: string(&pr["destination"]["branch"]["name"]),
                                head_ref: string(&pr["source"]["branch"]["name"]),
                                is_draft: pr["draft"] == true,
                                review_decision: Default::default(),
                            },
                        }
                    }),
            );
        }
        Ok((found, string(&source["mainbranch"]["name"])))
    }

    async fn create(&self, request: &NewPullRequest<'_>) -> Answer<Target> {
        let source = self.http.get(&repo(request.head_repository)).await?;
        let branch = self
            .http
            .get(&format!(
                "{}/refs/branches/{}",
                repo(request.head_repository),
                encode(request.head_branch)
            ))
            .await;
        if optional(branch)?.is_none_or(|branch| branch["target"]["hash"] != request.head_sha) {
            return Err(not_pushed("Bitbucket"));
        }
        let repository = request
            .base_repository
            .or(source["parent"]["full_name"].as_str())
            .unwrap_or(request.head_repository);
        let mut body = json!({
            "title": request.title,
            "description": request.body,
            "draft": request.draft,
            "source": {
                "branch": { "name": request.head_branch },
                "repository": { "full_name": request.head_repository },
            },
        });
        // Left out, Bitbucket uses the repository's main branch.
        if !request.base.trim().is_empty() {
            body["destination"] = json!({ "branch": { "name": request.base } });
        }
        let created = self
            .http
            .send(
                Method::POST,
                &format!("{}/pullrequests", repo(repository)),
                Some(&body),
            )
            .await?
            .json()?;
        Ok(Target {
            repository: repository.to_owned(),
            number: created["id"].as_u64().ok_or(ChangeRequestError::Decode)?,
        })
    }

    async fn log(&self, target: &Target, check: &ChangeRequestCheck) -> Answer<Option<String>> {
        // Only this repository's own pipelines have a log here, and a check's
        // link is whatever its author wrote.
        let Some(build) = build_number(&target.repository, &check.details_url) else {
            return Ok(None);
        };
        let steps = format!("{}/pipelines/{build}/steps", repo(&target.repository));
        let found = self.values(&steps, 2).await?;
        let failed = found.iter().filter(|step| {
            matches!(
                step["state"]["result"]["name"].as_str(),
                Some("FAILED" | "ERROR")
            )
        });
        let mut logs = String::new();
        for step in failed.take(3) {
            let Some(id) = step["uuid"].as_str() else {
                continue;
            };
            let log = self.http.log(&format!("{steps}/{}/log", encode(id))).await;
            if let Some(log) = optional(log)? {
                let name = step["name"].as_str().unwrap_or("Step");
                logs.push_str(&format!("{name}\n{}\n", log.trim_end()));
            }
        }
        Ok((!logs.is_empty()).then_some(logs))
    }
}

/// The number in `…/pipelines/results/12`, or in the older
/// `…/addon/pipelines/home#!/results/12`.
fn build_number(repository: &str, link: &str) -> Option<u64> {
    let path = link.strip_prefix("https://bitbucket.org/")?;
    let (start, rest) = path.split_at_checked(repository.len())?;
    if !start.eq_ignore_ascii_case(repository) {
        return None;
    }
    rest.strip_prefix("/pipelines/results/")
        .or_else(|| rest.strip_prefix("/addon/pipelines/home#!/results/"))?
        .split(['/', '?', '#'])
        .next()?
        .parse()
        .ok()
}
