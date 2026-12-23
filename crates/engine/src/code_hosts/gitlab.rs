//! GitLab's REST API v4, on gitlab.com and self-hosted servers.
use futures::future::try_join3;
use reqwest::Method;
use serde_json::{Value, json};
use zuse_protocol::change_request_assessment::{ChangeRequestCi, check_failed, check_status};
use zuse_protocol::*;

use super::address::{Site, Target};
use super::hosted::*;
use super::http::{Failure, Http, encode};
use super::*;

const DRAFT: [&str; 4] = ["Draft:", "[Draft]", "(Draft)", "WIP:"];

pub(super) struct Gitlab {
    pub(super) http: Http,
    pub(super) site: Site,
    pub(super) viewer: String,
}

/// GitLab 15.7 to 17.10 answer 500 for a larger page of a merge request's files.
const DIFF_PAGE: usize = 30;

/// What REST leaves out of a listed merge request.
const LIST_QUERY: &str = "query($path: ID!, $iids: [String!]) { project(fullPath: $path) { \
    mergeRequests(iids: $iids, first: 100) { nodes { iid approved approvedBy(first: 1) { nodes { username } } \
    reviewers(first: 20) { nodes { mergeRequestInteraction { reviewState } } } \
    headPipeline { status } diffStatsSummary { additions deletions } } } } }";

/// Line counts of files whose changes GitLab holds back as too large.
const FILES_QUERY: &str = "query($path: ID!, $iid: String!) { project(fullPath: $path) { \
    mergeRequest(iid: $iid) { diffStats { path additions deletions } } } }";

type Answer<T> = std::result::Result<T, Failure>;

fn project(repository: &str) -> String {
    format!("/projects/{}", encode(repository))
}

fn request(target: &Target) -> String {
    format!(
        "{}/merge_requests/{}",
        project(&target.repository),
        target.number
    )
}

fn actor(user: &Value) -> ChangeRequestActor {
    ChangeRequestActor {
        login: string(&user["username"]),
        avatar_url: user["avatar_url"].as_str().map(str::to_owned),
    }
}

fn state(mr: &Value) -> ChangeRequestState {
    match mr["state"].as_str() {
        _ if mr["merged_at"].is_string() => ChangeRequestState::Merged,
        Some("merged") => ChangeRequestState::Merged,
        Some("closed") => ChangeRequestState::Closed,
        // `locked` is a merge in progress.
        _ => ChangeRequestState::Open,
    }
}

fn is_draft(mr: &Value) -> bool {
    // The second is what servers before 14 call it.
    mr["draft"].as_bool().or(mr["work_in_progress"].as_bool()) == Some(true)
}

/// A title without its draft marker, which Zuse shows as a state.
fn title(mr: &Value) -> String {
    let title = mr["title"].as_str().unwrap_or_default();
    if is_draft(mr) {
        undrafted(title, &DRAFT).into()
    } else {
        title.into()
    }
}

fn mergeability(mr: &Value) -> ChangeRequestMergeability {
    if mr["has_conflicts"] == true {
        return ChangeRequestMergeability::Conflicting;
    }
    match mr["detailed_merge_status"].as_str() {
        Some("conflict") => return ChangeRequestMergeability::Conflicting,
        Some("unchecked" | "checking" | "preparing") => return ChangeRequestMergeability::Unknown,
        _ => {}
    }
    match mr["merge_status"].as_str() {
        Some(
            "unchecked" | "checking" | "cannot_be_merged_recheck" | "cannot_be_merged_rechecking",
        ) => ChangeRequestMergeability::Unknown,
        // Without conflicts this is a rule of the project, such as an approval.
        Some(_) => ChangeRequestMergeability::Mergeable,
        None => ChangeRequestMergeability::Unknown,
    }
}

/// A job or pipeline status in the words the check list uses.
fn check(name: &str, status: &str, url: &Value) -> ChangeRequestCheck {
    let (progress, conclusion) = match status {
        "success" => ("COMPLETED", "SUCCESS"),
        "failed" => ("COMPLETED", "FAILURE"),
        "canceled" | "canceling" => ("COMPLETED", "CANCELLED"),
        // Neither blocks: one was left out, the other waits for a person.
        "skipped" | "manual" => ("COMPLETED", "SKIPPED"),
        "running" => ("IN_PROGRESS", ""),
        _ => ("QUEUED", ""),
    };
    ChangeRequestCheck {
        name: name.into(),
        status: progress.into(),
        conclusion: conclusion.into(),
        details_url: string(url),
        ..Default::default()
    }
}

/// The pipeline's jobs. A state its jobs don't explain (a failed child
/// pipeline, an invalid configuration) shows as the pipeline itself.
fn checks(pipeline: &Value, jobs: &[Value], bridges: &[Value]) -> Vec<ChangeRequestCheck> {
    let mut checks: Vec<_> = jobs
        .iter()
        .chain(bridges)
        .map(|job| {
            // A job that starts another pipeline is as good as that pipeline.
            let child = &job["downstream_pipeline"];
            let status = child["status"]
                .as_str()
                .or(job["status"].as_str())
                .unwrap_or_default();
            let link = if child["web_url"].is_string() {
                &child["web_url"]
            } else {
                &job["web_url"]
            };
            let mut check = check(job["name"].as_str().unwrap_or("Job"), status, link);
            // It doesn't block, and it didn't pass either.
            if matches!(status, "failed" | "canceled" | "canceling") && job["allow_failure"] == true
            {
                check.conclusion = "NEUTRAL".into();
            }
            // Only a job has a log.
            check.database_id = job["id"].as_u64().filter(|_| !child.is_object());
            check.started_at = string(&job["started_at"]);
            check.completed_at = string(&job["finished_at"]);
            check
        })
        .collect();
    let overall = check(
        "Pipeline",
        pipeline["status"].as_str().unwrap_or_default(),
        &pipeline["web_url"],
    );
    let explained = match overall.conclusion.as_str() {
        "FAILURE" | "CANCELLED" => checks.iter().any(|c| check_failed(&check_status(c))),
        "" => checks.iter().any(|c| c.conclusion.is_empty()),
        _ => !checks.is_empty(),
    };
    if !explained {
        checks.insert(0, overall);
    }
    checks
}

/// One file's change as Git prints it.
fn file_diff(file: &Value) -> String {
    let old = file["old_path"].as_str().unwrap_or_default();
    let new = file["new_path"].as_str().unwrap_or_default();
    let diff = file["diff"].as_str().unwrap_or_default();
    let mode = |key: &str| file[key].as_str().unwrap_or("100644").to_owned();
    let mut out = format!("diff --git a/{old} b/{new}\n");
    let created = file["new_file"] == true;
    let deleted = file["deleted_file"] == true;
    if created {
        out.push_str(&format!("new file mode {}\n", mode("b_mode")));
    } else if deleted {
        out.push_str(&format!("deleted file mode {}\n", mode("a_mode")));
    } else if file["renamed_file"] == true {
        out.push_str(&format!("rename from {old}\nrename to {new}\n"));
    }
    if diff.starts_with("@@") {
        let from = if created {
            "/dev/null".into()
        } else {
            format!("a/{old}")
        };
        let to = if deleted {
            "/dev/null".into()
        } else {
            format!("b/{new}")
        };
        out.push_str(&format!("--- {from}\n+++ {to}\n"));
    }
    out.push_str(diff);
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

fn unified(files: &[Value]) -> String {
    files.iter().map(file_diff).collect()
}

/// Splits discussions into the conversation and threads on the diff.
fn conversation(
    discussions: &[Value],
    url: &str,
    head: &str,
) -> (Vec<ChangeRequestComment>, Vec<ChangeRequestReviewThread>) {
    let mut comments = Vec::new();
    let mut threads = Vec::new();
    for discussion in discussions {
        let notes: Vec<&Value> = discussion["notes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|note| {
                note["system"] != true
                    && note["body"]
                        .as_str()
                        .is_some_and(|body| !body.trim().is_empty())
            })
            .collect();
        let Some(first) = notes.first() else { continue };
        let mapped: Vec<_> = notes
            .iter()
            .enumerate()
            .map(|(index, note)| ChangeRequestComment {
                id: note["id"].to_string(),
                url: format!("{url}#note_{}", note["id"]),
                reply_to: (index > 0).then(|| ChangeRequestCommentReference {
                    id: first["id"].to_string(),
                }),
                author: actor(&note["author"]),
                body: string(&note["body"]),
                created_at: string(&note["created_at"]),
                ..Default::default()
            })
            .collect();
        let position = &first["position"];
        if !position.is_object() {
            comments.extend(mapped);
            continue;
        }
        let new_line = position["new_line"].as_u64();
        let old_line = position["old_line"].as_u64();
        let side = if new_line.is_some() { "RIGHT" } else { "LEFT" };
        let start = &position["line_range"]["start"];
        let start_line = start["new_line"].as_u64().or(start["old_line"].as_u64());
        let line = new_line.or(old_line);
        // GitLab moves a thread along with its line; one still at an older
        // commit is about lines that have since changed.
        let outdated = position["head_sha"].as_str().is_some_and(|sha| sha != head);
        threads.push(ChangeRequestReviewThread {
            id: string(&discussion["id"]),
            is_resolved: notes.iter().any(|note| note["resolvable"] == true)
                && notes
                    .iter()
                    .filter(|note| note["resolvable"] == true)
                    .all(|note| note["resolved"] == true),
            is_outdated: outdated,
            path: position["new_path"]
                .as_str()
                .or(position["old_path"].as_str())
                .unwrap_or_default()
                .into(),
            line: line.filter(|_| !outdated),
            start_line: start_line.filter(|start| !outdated && Some(*start) != line),
            original_line: line,
            original_start_line: start_line.filter(|start| Some(*start) != line),
            diff_side: side.into(),
            comments: mapped,
            ..Default::default()
        });
    }
    (comments, threads)
}

fn listed_decision(more: &Value) -> ChangeRequestReviewDecision {
    let some = |list: &Value| list.as_array().is_some_and(|found| !found.is_empty());
    let changes = more["reviewers"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|user| user["mergeRequestInteraction"]["reviewState"] == "REQUESTED_CHANGES");
    if changes {
        ChangeRequestReviewDecision::ChangesRequested
    } else if some(&more["approvedBy"]["nodes"]) && more["approved"] == true {
        ChangeRequestReviewDecision::Approved
    } else {
        Default::default()
    }
}

/// Why GitLab won't merge yet. Its own answer is only "Method Not Allowed".
fn merge_blocker(mr: &Value) -> String {
    match mr["detailed_merge_status"].as_str().unwrap_or_default() {
        "conflict" => "Resolve this merge request's conflicts first.",
        "draft_status" => "Mark this merge request as ready first.",
        "ci_must_pass" | "ci_still_running" => "The pipeline must succeed before this can merge.",
        "not_approved" | "approvals_syncing" => "This merge request still needs approval.",
        "requested_changes" => "A reviewer requested changes.",
        "discussions_not_resolved" => "Resolve every thread before merging.",
        "need_rebase" => "Rebase this branch onto its target first.",
        "not_open" => "This merge request is no longer open.",
        "unchecked" | "checking" | "preparing" => {
            "GitLab is still checking this merge request. Try again in a moment."
        }
        _ => "GitLab won't merge this. Your access or the project's merge settings don't allow it.",
    }
    .into()
}

/// A file whose changes GitLab left out for their size.
fn withheld(file: &Value) -> bool {
    file["diff"].as_str().is_none_or(str::is_empty)
        && (file["too_large"] == true || file["collapsed"] == true)
}

/// What a project's settings allow. GitLab merges in the one way the project
/// chose, and squashing is a separate choice.
fn allowed(project: &Value) -> CodeHostInfo {
    let rebases = matches!(
        project["merge_method"].as_str(),
        Some("ff" | "rebase_merge")
    );
    let squash = project["squash_option"].as_str().unwrap_or_default();
    allowing(CodeHostKind::Gitlab, |method| match method {
        ChangeRequestMergeMethod::Squash => squash != "never",
        ChangeRequestMergeMethod::Merge => !rebases && squash != "always",
        ChangeRequestMergeMethod::Rebase => rebases && squash != "always",
    })
}

impl Gitlab {
    async fn pages(&self, path: &str, pages: usize) -> Answer<Vec<Value>> {
        self.http.list(path, "per_page", 100, pages).await
    }

    async fn checks(&self, mr: &Value) -> Answer<Option<Vec<ChangeRequestCheck>>> {
        let pipeline = &mr["head_pipeline"];
        let Some(id) = pipeline["id"].as_u64() else {
            return Ok(Some(Vec::new()));
        };
        // A fork's pipeline can run in either project.
        let project = pipeline["project_id"]
            .as_u64()
            .or(mr["project_id"].as_u64())
            .unwrap_or_default();
        let path = format!("/projects/{project}/pipelines/{id}");
        let (jobs, bridges) = (format!("{path}/jobs"), format!("{path}/bridges"));
        let (jobs, bridges) =
            futures::try_join!(async { optional(self.pages(&jobs, 3).await) }, async {
                optional(self.pages(&bridges, 1).await)
            },)?;
        Ok(Some(checks(
            pipeline,
            &jobs.unwrap_or_default(),
            &bridges.unwrap_or_default(),
        )))
    }

    async fn graphql(&self, query: &str, variables: Value) -> Answer<Option<Value>> {
        let url = format!("{}/api/graphql", self.site.web());
        self.http.graphql(&url, query, variables).await
    }

    /// A merge request's files, by whichever way this server has.
    async fn files(&self, target: &Target) -> Answer<Vec<Value>> {
        let path = request(target);
        match self
            .http
            .list(&format!("{path}/diffs"), "per_page", DIFF_PAGE, 20)
            .await
        {
            // Before 15.7 there was only one answer with everything in it.
            Err(Failure::Refused(404, _)) => {
                let mut mr = self
                    .http
                    .get(&format!("{path}/changes?access_raw_diffs=true"))
                    .await?;
                match mr["changes"].take() {
                    Value::Array(files) => Ok(files),
                    _ => Err(ChangeRequestError::Decode.into()),
                }
            }
            files => files,
        }
    }

    /// Files with their line counts. GitLab leaves out the changes of large
    /// files, and its other API still counts them.
    async fn counted(&self, target: &Target, files: &[Value]) -> Answer<Vec<ChangeRequestFile>> {
        let stats = if files.iter().any(withheld) {
            let variables = json!({
                "path": target.repository, "iid": target.number.to_string(),
            });
            self.graphql(FILES_QUERY, variables).await?
        } else {
            None
        };
        let stats = stats.unwrap_or_default();
        let stats = &stats["project"]["mergeRequest"]["diffStats"];
        Ok(files
            .iter()
            .map(|file| {
                let path = string(&file["new_path"]);
                let known = stats
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|stat| withheld(file) && stat["path"] == path.as_str());
                let (additions, deletions) = match known {
                    Some(stat) => (
                        stat["additions"].as_u64().unwrap_or_default(),
                        stat["deletions"].as_u64().unwrap_or_default(),
                    ),
                    None => count_lines(file["diff"].as_str().unwrap_or_default()),
                };
                ChangeRequestFile {
                    path,
                    additions,
                    deletions,
                }
            })
            .collect())
    }

    /// `owner/name` of the project the branch is in.
    async fn source_repository(&self, target: &Target, mr: &Value) -> Answer<Option<String>> {
        let source = mr["source_project_id"].as_u64();
        if source.is_none() || source == mr["target_project_id"].as_u64() {
            return Ok(source.map(|_| target.repository.clone()));
        }
        let found = self
            .http
            .get(&format!("/projects/{}", source.unwrap_or_default()))
            .await;
        Ok(optional(found)?.map(|found| string(&found["path_with_namespace"])))
    }

    async fn title(&self, target: &Target) -> Answer<(String, bool)> {
        let mr = self.http.get(&request(target)).await?;
        Ok((
            undrafted(mr["title"].as_str().unwrap_or_default(), &DRAFT).to_owned(),
            is_draft(&mr),
        ))
    }

    async fn put(&self, target: &Target, body: Value) -> Answer<()> {
        self.http
            .send(Method::PUT, &request(target), Some(&body))
            .await?;
        Ok(())
    }

    /// The head to merge once the branch is on top of its target, moving it
    /// there if it isn't.
    async fn rebased(&self, target: &Target, head: Option<String>) -> Answer<String> {
        let mr = self.http.get(&request(target)).await?;
        let now = string(&mr["sha"]);
        if head.is_some_and(|head| head != now) {
            return Err(refused(HEAD_MOVED));
        }
        if mr["detailed_merge_status"] != "need_rebase" {
            return Ok(now);
        }
        let path = format!("{}/rebase", request(target));
        self.http.send(Method::PUT, &path, None).await?;
        let path = format!("{}?include_rebase_in_progress=true", request(target));
        for _ in 0..20 {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            let mr = self.http.get(&path).await?;
            if let Some(error) = mr["merge_error"].as_str().filter(|e| !e.is_empty()) {
                return Err(refused(error));
            }
            if mr["rebase_in_progress"] != true && mr["sha"] != now.as_str() {
                return Ok(string(&mr["sha"]));
            }
        }
        Err(refused(
            "GitLab is still rebasing this branch. Merge again when it has finished.",
        ))
    }

    async fn merge(
        &self,
        target: &Target,
        method: ChangeRequestMergeMethod,
        head: Option<&str>,
        auto: bool,
    ) -> Answer<()> {
        let settings = self
            .http
            .get(&format!("{}?license=false", project(&target.repository)))
            .await;
        let settings = optional(settings)?.unwrap_or_default();
        let mut head = head.map(str::to_owned);
        if method == ChangeRequestMergeMethod::Rebase {
            head = Some(self.rebased(target, head).await?);
        }
        let mut body = json!({ "squash": method == ChangeRequestMergeMethod::Squash });
        if let Some(head) = head {
            body["sha"] = head.into();
        }
        // A merge train is only joined by asking for an automatic merge.
        if auto || settings["merge_trains_enabled"] == true {
            // The first is the current name, the second what older servers use.
            body["auto_merge"] = true.into();
            body["merge_when_pipeline_succeeds"] = true.into();
        }
        let path = format!("{}/merge", request(target));
        match self.http.send(Method::PUT, &path, Some(&body)).await {
            Ok(_) => Ok(()),
            Err(Failure::Refused(409, _)) => Err(refused(HEAD_MOVED)),
            Err(Failure::Refused(401 | 403 | 405 | 422, _)) => {
                let mr = self.http.get(&request(target)).await?;
                Err(refused(merge_blocker(&mr)))
            }
            Err(failure) => Err(failure),
        }
    }
}

#[async_trait]
impl HostApi for Gitlab {
    async fn viewer(&self) -> Answer<String> {
        let user = self.http.get("/user").await?;
        user["username"]
            .as_str()
            .map(str::to_owned)
            .ok_or(ChangeRequestError::Decode.into())
    }

    async fn stamp(&self, target: &Target) -> Answer<Value> {
        let path = request(target);
        let approvals = format!("{path}/approvals");
        let (mr, approvals) = futures::try_join!(self.http.get(&path), async {
            optional(self.http.get(&approvals).await)
        })?;
        let pipeline = &mr["head_pipeline"];
        // A running pipeline's jobs finish without the pipeline changing.
        let running = matches!(
            pipeline["status"].as_str(),
            Some("created" | "pending" | "preparing" | "running" | "waiting_for_resource")
        );
        let jobs = match pipeline["id"].as_u64().filter(|_| running) {
            Some(id) => {
                let project = pipeline["project_id"]
                    .as_u64()
                    .or(mr["project_id"].as_u64())
                    .unwrap_or_default();
                let jobs = format!("/projects/{project}/pipelines/{id}/jobs");
                optional(self.pages(&jobs, 1).await)?.unwrap_or_default()
            }
            None => Vec::new(),
        };
        Ok(json!([
            picked(
                &mr,
                &[
                    "updated_at",
                    "title",
                    "state",
                    "sha",
                    "target_branch",
                    "user_notes_count",
                    "detailed_merge_status",
                    "merge_status",
                    "has_conflicts",
                    "blocking_discussions_resolved",
                    "merge_when_pipeline_succeeds",
                    "diff_refs",
                ],
            ),
            picked(pipeline, &["id", "status", "updated_at"]),
            each(&Value::Array(jobs), &["id", "status"]),
            approvals.map(|approvals| {
                json!([
                    approvals["approved"],
                    each(&approvals["approved_by"], &["user"]),
                ])
            }),
        ]))
    }

    async fn detail(&self, target: &Target) -> Answer<ChangeRequestDetail> {
        let path = request(target);
        let mut mr = self.http.get(&path).await?;
        let (approvals, discussions) = (format!("{path}/approvals"), format!("{path}/discussions"));
        let commits = format!("{path}/commits?with_stats=true");
        let settings = format!("{}?license=false", project(&target.repository));
        let ((approvals, discussions, files), (commits, checks, source), settings) = futures::try_join!(
            try_join3(
                async { optional(self.http.get(&approvals).await) },
                self.pages(&discussions, 10),
                async {
                    let files = optional(self.files(target).await)?.unwrap_or_default();
                    self.counted(target, &files).await
                },
            ),
            try_join3(
                async { optional(self.pages(&commits, 3).await) },
                self.checks(&mr),
                self.source_repository(target, &mr),
            ),
            async { optional(self.http.get(&settings).await) },
        )?;
        // Reading a merge request starts GitLab's check for conflicts, which
        // is usually done by the time the rest has arrived.
        if state(&mr) == ChangeRequestState::Open
            && mergeability(&mr) == ChangeRequestMergeability::Unknown
        {
            let again = self.http.get(&path).await?;
            if again["sha"] == mr["sha"] {
                mr = again;
            }
        }
        let head = string(&mr["sha"]);
        let url = super::address::link(CodeHostKind::Gitlab, &self.site, target);
        let (comments, threads) = conversation(&discussions, &url, &head);
        let approvals = approvals.unwrap_or_default();
        let reviews: Vec<_> = approvals["approved_by"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|approval| ChangeRequestComment {
                id: format!("approval-{}", approval["user"]["id"]),
                author: actor(&approval["user"]),
                state: "APPROVED".into(),
                submitted_at: string(&approval["approved_at"]),
                ..Default::default()
            })
            .collect();
        let decision = if mr["detailed_merge_status"] == "requested_changes" {
            "CHANGES_REQUESTED"
        } else if approvals["approvals_left"].as_u64().unwrap_or(0) > 0 {
            "REVIEW_REQUIRED"
        } else if !reviews.is_empty() {
            "APPROVED"
        } else {
            ""
        };
        Ok(ChangeRequestDetail {
            host: Some(allowed(&settings.unwrap_or_default())),
            title: title(&mr),
            body: string(&mr["description"]),
            author: actor(&mr["author"]),
            base_ref_name: string(&mr["target_branch"]),
            base_ref_oid: string(&mr["diff_refs"]["base_sha"]),
            head_ref_name: string(&mr["source_branch"]),
            head_ref_oid: head,
            head_repository: source
                .map(|name_with_owner| ChangeRequestHeadRepository { name_with_owner }),
            ci: checks
                .as_deref()
                .map(ChangeRequestCi::from_checks)
                .unwrap_or_default(),
            viewer_review_requested: Some(
                mr["reviewers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|user| user["username"] == self.viewer.as_str()),
            ),
            state: match state(&mr) {
                ChangeRequestState::Merged => "MERGED",
                ChangeRequestState::Closed => "CLOSED",
                ChangeRequestState::Open => "OPEN",
            }
            .into(),
            is_draft: is_draft(&mr),
            review_decision: decision.into(),
            mergeable: match mergeability(&mr) {
                ChangeRequestMergeability::Mergeable => "MERGEABLE",
                ChangeRequestMergeability::Conflicting => "CONFLICTING",
                ChangeRequestMergeability::Unknown => "UNKNOWN",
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
                    // GitLab lists the newest first.
                    .rev()
                    .map(|commit| ChangeRequestCommit {
                        oid: string(&commit["id"]),
                        message_headline: string(&commit["title"]),
                        authored_date: string(&commit["authored_date"]),
                        committed_date: commit["committed_date"]
                            .as_str()
                            .or(commit["created_at"].as_str())
                            .unwrap_or_default()
                            .into(),
                        authors: vec![ChangeRequestCommitAuthor {
                            login: None,
                            name: commit["author_name"].as_str().map(str::to_owned),
                        }],
                        additions: commit["stats"]["additions"].as_u64(),
                        deletions: commit["stats"]["deletions"].as_u64(),
                    })
                    .collect()
            }),
            auto_merge_request: (mr["merge_when_pipeline_succeeds"] == true
                || mr["auto_merge_enabled"] == true)
                .then(|| ChangeRequestAutoMerge {
                    merge_method: if mr["squash_on_merge"].as_bool().or(mr["squash"].as_bool())
                        == Some(true)
                    {
                        "SQUASH"
                    } else {
                        "MERGE"
                    }
                    .into(),
                }),
            ..Default::default()
        })
    }

    async fn diff(&self, target: &Target, revisions: Option<(&str, &str)>) -> Answer<String> {
        if let Some((head, base)) = revisions {
            let path = format!(
                "{}/repository/compare?from={base}&to={head}",
                project(&target.repository)
            );
            let compared = self.http.get(&path).await?;
            return Ok(unified(
                compared["diffs"].as_array().map_or(&[][..], Vec::as_slice),
            ));
        }
        let files = self.files(target).await?;
        if files.iter().any(withheld) {
            // The whole diff as one text, from GitLab 17.9.
            let raw = self
                .http
                .text(&format!("{}/raw_diffs", request(target)))
                .await;
            if let Some(raw) = optional(raw)?.filter(|raw| !raw.trim().is_empty()) {
                return Ok(raw);
            }
        }
        Ok(unified(&files))
    }

    async fn commit_diff(&self, repository: &str, oid: &str) -> Answer<String> {
        let path = format!("{}/repository/commits/{oid}/diff", project(repository));
        Ok(unified(&self.pages(&path, 5).await?))
    }

    async fn comment(&self, target: &Target, body: &str) -> Answer<ChangeRequestComment> {
        let note = self
            .http
            .send(
                Method::POST,
                &format!("{}/notes", request(target)),
                Some(&json!({ "body": body })),
            )
            .await?
            .json()?;
        let url = super::address::link(CodeHostKind::Gitlab, &self.site, target);
        Ok(ChangeRequestComment {
            id: note["id"].to_string(),
            url: format!("{url}#note_{}", note["id"]),
            author: actor(&note["author"]),
            body: string(&note["body"]),
            created_at: string(&note["created_at"]),
            ..Default::default()
        })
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
                format!("Draft: {title}")
            } else {
                title.to_owned()
            }
        };
        match update {
            Update::Merge { method } => self.merge(target, method, head, false).await,
            Update::EnableAutoMerge { method } => self.merge(target, method, head, true).await,
            Update::DisableAutoMerge => {
                let path = format!("{}/cancel_merge_when_pipeline_succeeds", request(target));
                self.http.send(Method::POST, &path, None).await?;
                Ok(())
            }
            Update::Close => self.put(target, json!({ "state_event": "close" })).await,
            Update::Reopen => self.put(target, json!({ "state_event": "reopen" })).await,
            Update::MarkReady | Update::MarkDraft => {
                let (title, _) = self.title(target).await?;
                let title = titled(&title, update == Update::MarkDraft);
                self.put(target, json!({ "title": title })).await
            }
            Update::Edit { title, body } => {
                let (_, draft) = self.title(target).await?;
                let title = titled(&title, draft);
                self.put(target, json!({ "title": title, "description": body }))
                    .await
            }
            Update::AddReviewers { reviewers } => {
                let mr = self.http.get(&request(target)).await?;
                let mut ids: Vec<u64> = mr["reviewers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|user| user["id"].as_u64())
                    .collect();
                for reviewer in reviewers {
                    let found = self
                        .http
                        .get(&format!("/users?username={}", encode(&reviewer)))
                        .await?;
                    let id = found[0]["id"]
                        .as_u64()
                        .ok_or_else(|| refused(format!("GitLab has no user named {reviewer}.")))?;
                    if !ids.contains(&id) {
                        ids.push(id);
                    }
                }
                self.put(target, json!({ "reviewer_ids": ids })).await
            }
        }
    }

    async fn list(
        &self,
        repository: &str,
        filter: ChangeRequestFilter,
        page: u32,
    ) -> Answer<Listed> {
        let viewer = encode(&self.viewer);
        let query = match filter {
            ChangeRequestFilter::Authored => format!("state=opened&author_username={viewer}"),
            ChangeRequestFilter::Reviewing => format!("state=opened&reviewer_username={viewer}"),
            ChangeRequestFilter::All => "state=opened".into(),
            ChangeRequestFilter::Merged => "state=merged".into(),
            ChangeRequestFilter::AllStates => "state=all".into(),
        };
        let reply = self
            .http
            .send(
                Method::GET,
                &format!(
                    "{}/merge_requests?{query}&order_by=updated_at&sort=desc&per_page=50&page={page}",
                    project(repository)
                ),
                None,
            )
            .await?;
        let found = reply.json()?;
        let found = found.as_array().ok_or(ChangeRequestError::Decode)?;
        let iids: Vec<String> = found.iter().map(|mr| mr["iid"].to_string()).collect();
        // The list itself is already right without these.
        let more = if iids.is_empty() {
            None
        } else {
            let variables = json!({ "path": repository, "iids": iids });
            self.graphql(LIST_QUERY, variables).await.ok().flatten()
        }
        .unwrap_or_default();
        let more = &more["project"]["mergeRequests"]["nodes"];
        let items = found
            .iter()
            .map(|mr| {
                let more = more
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|node| node["iid"] == mr["iid"].to_string().as_str())
                    .unwrap_or(&Value::Null);
                ChangeRequestListItem {
                    provider: String::new(),
                    author: actor(&mr["author"]),
                    repository: String::new(),
                    head_ref_oid: string(&mr["sha"]),
                    ci: more["headPipeline"]["status"]
                        .as_str()
                        .map(|status| {
                            let status =
                                check("Pipeline", &status.to_ascii_lowercase(), &Value::Null);
                            ChangeRequestCi::from_checks(&[status])
                        })
                        .unwrap_or_default(),
                    viewer_did_author: None,
                    viewer_review_requested: Some(
                        mr["reviewers"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .any(|user| user["username"] == self.viewer.as_str()),
                    ),
                    number: mr["iid"].as_u64().unwrap_or_default(),
                    title: title(mr),
                    url: String::new(),
                    state: state(mr),
                    is_draft: is_draft(mr),
                    review_decision: listed_decision(more),
                    additions: more["diffStatsSummary"]["additions"]
                        .as_u64()
                        .unwrap_or_default(),
                    deletions: more["diffStatsSummary"]["deletions"]
                        .as_u64()
                        .unwrap_or_default(),
                    mergeability: mergeability(mr),
                    created_at: time(&mr["created_at"]),
                    updated_at: time(&mr["updated_at"]),
                }
            })
            .collect();
        Ok(Listed {
            items,
            total: reply.count("x-total"),
            more: reply.more(found.len(), 50),
        })
    }

    async fn find(&self, repository: &str, branch: &str) -> Answer<(Vec<Found>, String)> {
        let source = self.http.get(&project(repository)).await?;
        let id = source["id"].as_u64();
        let parent = source["forked_from_project"]["path_with_namespace"].as_str();
        let mut found = Vec::new();
        for repository in parent.into_iter().chain([repository]) {
            let requests = self
                .http
                .get(&format!(
                    "{}/merge_requests?source_branch={}&state=all&order_by=updated_at&sort=desc&per_page=20",
                    project(repository),
                    encode(branch)
                ))
                .await;
            // A fork's parent may not be visible to this sign-in.
            let requests = optional(requests)?.unwrap_or_default();
            found.extend(
                requests
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|mr| mr["source_project_id"].as_u64() == id)
                    .map(|mr| {
                        let number = mr["iid"].as_u64().unwrap_or_default();
                        Found {
                            target: Target {
                                repository: repository.into(),
                                number,
                            },
                            summary: ChangeRequestSummary {
                                provider: String::new(),
                                number,
                                title: title(mr),
                                url: String::new(),
                                state: state(mr),
                                base_ref: string(&mr["target_branch"]),
                                head_ref: string(&mr["source_branch"]),
                                is_draft: is_draft(mr),
                                review_decision: Default::default(),
                            },
                        }
                    }),
            );
        }
        Ok((found, string(&source["default_branch"])))
    }

    async fn create(&self, request: &NewPullRequest<'_>) -> Answer<Target> {
        let source = self.http.get(&project(request.head_repository)).await?;
        let branch = self
            .http
            .get(&format!(
                "{}/repository/branches/{}",
                project(request.head_repository),
                encode(request.head_branch)
            ))
            .await;
        if optional(branch)?.is_none_or(|branch| branch["commit"]["id"] != request.head_sha) {
            return Err(not_pushed("GitLab"));
        }
        let parent = source["forked_from_project"]["path_with_namespace"].as_str();
        let repository = request
            .base_repository
            .or(parent)
            .unwrap_or(request.head_repository);
        let into = if repository == request.head_repository {
            source.clone()
        } else {
            self.http.get(&project(repository)).await?
        };
        let base = if request.base.trim().is_empty() {
            string(&into["default_branch"])
        } else {
            request.base.to_owned()
        };
        let title = undrafted(request.title, &DRAFT);
        let created = self
            .http
            .send(
                Method::POST,
                &format!("{}/merge_requests", project(request.head_repository)),
                Some(&json!({
                    "source_branch": request.head_branch,
                    "target_branch": base,
                    "target_project_id": into["id"],
                    "title": if request.draft {
                        format!("Draft: {title}")
                    } else {
                        request.title.to_owned()
                    },
                    "description": request.body,
                })),
            )
            .await?
            .json()?;
        Ok(Target {
            repository: into["path_with_namespace"]
                .as_str()
                .unwrap_or(repository)
                .to_owned(),
            number: created["iid"].as_u64().ok_or(ChangeRequestError::Decode)?,
        })
    }

    async fn log(&self, _: &Target, check: &ChangeRequestCheck) -> Answer<Option<String>> {
        // The job's own link names its project, which a fork's jobs need.
        let project_of = check
            .details_url
            .strip_prefix(self.site.web())
            .and_then(|rest| rest.trim_start_matches('/').split_once("/-/jobs/"));
        let (Some(id), Some((repository, _))) = (check.database_id, project_of) else {
            return Ok(None);
        };
        self.http
            .log(&format!("{}/jobs/{id}/trace", project(repository)))
            .await
            .map(Some)
    }
}
