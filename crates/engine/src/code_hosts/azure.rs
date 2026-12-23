//! Azure DevOps' REST API, on dev.azure.com and on a company's own server.
//!
//! A repository is `Project/repo` below the organization the sign-in is for.
//! Azure has no diffs in its API, only both versions of every file, so diffs
//! are made here.
use std::collections::HashSet;
use std::sync::Arc;

use futures::StreamExt;
use futures::future::try_join3;
use reqwest::Method;
use serde_json::{Value, json};
use zuse_protocol::change_request_assessment::ChangeRequestCi;
use zuse_protocol::*;

use super::address::{Site, Target};
use super::hosted::*;
use super::http::{Failure, Http, encode};
use super::*;

pub(super) struct Azure {
    pub(super) http: Http,
    pub(super) site: Site,
    pub(super) viewer: String,
    pub(super) kept: Kept,
}

type Answer<T> = std::result::Result<T, Failure>;

const BUILD_POLICY: &str = "0609b952-1397-4640-95ec-e00a01b2c241";
const STATUS_POLICY: &str = "cbdc66da-9728-4af8-aada-9a5a32e4a226";
const MERGE_POLICY: &str = "fa4e907d-c16b-4a4c-9dfa-4916e5d171ab";
const NOBODY: &str = "00000000-0000-0000-0000-000000000000";
const PAGE: usize = 50;
/// A file above this is listed without its changes.
const FILE_LIMIT: usize = 512 * 1024;
const FILES: usize = 300;
/// Counting lines means making the diff, so a larger request goes without.
const COUNTED_FILES: usize = 60;
const DIFF_LIMIT: usize = 4 * 1024 * 1024;
const KEPT: usize = 32;

fn project(repository: &str) -> &str {
    repository.split_once('/').map_or(repository, |(p, _)| p)
}

fn repo(repository: &str) -> String {
    let (project, name) = repository.split_once('/').unwrap_or((repository, ""));
    format!("/{project}/_apis/git/repositories/{name}")
}

fn request(target: &Target) -> String {
    format!(
        "{}/pullrequests/{}",
        repo(&target.repository),
        target.number
    )
}

fn versioned(path: &str) -> String {
    // Understood by Azure DevOps Server from 2020 on, and by the cloud.
    let join = if path.contains('?') { '&' } else { '?' };
    format!("{path}{join}api-version=6.0")
}

fn actor(user: &Value) -> ChangeRequestActor {
    ChangeRequestActor {
        // Azure's unique name is an email address, which isn't how people know
        // each other. Who is who is decided by [`is`], not by this.
        login: user["displayName"]
            .as_str()
            .filter(|name| !name.is_empty())
            .or(user["uniqueName"].as_str())
            .unwrap_or_default()
            .into(),
        // Azure's pictures need the sign-in.
        avatar_url: None,
    }
}

/// Whether `user` is the account `unique` names. Two people can share a name.
fn is(user: &Value, unique: &str) -> bool {
    !unique.is_empty()
        && user["uniqueName"]
            .as_str()
            .is_some_and(|name| name.eq_ignore_ascii_case(unique))
}

fn state(pr: &Value) -> ChangeRequestState {
    match pr["status"].as_str() {
        Some("completed") => ChangeRequestState::Merged,
        Some("abandoned") => ChangeRequestState::Closed,
        _ => ChangeRequestState::Open,
    }
}

fn mergeability(pr: &Value) -> ChangeRequestMergeability {
    match pr["mergeStatus"].as_str() {
        Some("succeeded") => ChangeRequestMergeability::Mergeable,
        Some("conflicts") => ChangeRequestMergeability::Conflicting,
        // A policy that rejects the merge shows as its check or its review,
        // and `failure` is an attempt that went wrong. Neither is a conflict.
        _ => ChangeRequestMergeability::Unknown,
    }
}

/// Why Azure left a request open that was to be completed.
fn left_open(pr: &Value) -> Option<String> {
    if pr["status"] != "active" {
        return None;
    }
    let said = pr["mergeFailureMessage"]
        .as_str()
        .filter(|reason| !reason.trim().is_empty());
    let reason = match pr["mergeStatus"].as_str()? {
        "conflicts" => "Resolve this pull request's conflicts first.",
        "rejectedByPolicy" => said.unwrap_or("A branch policy doesn't allow this merge yet."),
        "failure" => said.unwrap_or("Azure DevOps couldn't merge this. Try again in a moment."),
        _ => return None,
    };
    Some(reason.to_owned())
}

fn branch(name: &Value) -> String {
    let name = name.as_str().unwrap_or_default();
    name.strip_prefix("refs/heads/").unwrap_or(name).to_owned()
}

/// A reviewer's vote: 10 and 5 approve, -5 waits for the author, -10 rejects.
fn vote(reviewer: &Value) -> Option<&'static str> {
    match reviewer["vote"].as_i64()? {
        5.. => Some("APPROVED"),
        ..=-5 => Some("CHANGES_REQUESTED"),
        _ => None,
    }
}

fn decision(pr: &Value) -> ChangeRequestReviewDecision {
    let reviewers = || pr["reviewers"].as_array().into_iter().flatten();
    if reviewers().any(|r| vote(r) == Some("CHANGES_REQUESTED")) {
        ChangeRequestReviewDecision::ChangesRequested
    } else if reviewers().any(|r| r["isRequired"] == true && vote(r).is_none()) {
        ChangeRequestReviewDecision::ReviewRequired
    } else if reviewers().any(|r| vote(r) == Some("APPROVED")) {
        ChangeRequestReviewDecision::Approved
    } else {
        Default::default()
    }
}

/// Whether a policy is in force.
fn applies(evaluation: &Value, kind: &str) -> bool {
    let policy = &evaluation["configuration"];
    policy["isEnabled"] != false
        && policy["isDeleted"] != true
        && policy["type"]["id"]
            .as_str()
            .is_some_and(|id| id.eq_ignore_ascii_case(kind))
}

/// A build or status policy as a check. The other policies wait for people, so
/// as checks they would never finish.
fn check(evaluation: &Value, draft: bool) -> Option<ChangeRequestCheck> {
    if !applies(evaluation, BUILD_POLICY) && !applies(evaluation, STATUS_POLICY) {
        return None;
    }
    let policy = &evaluation["configuration"];
    let context = &evaluation["context"];
    let settings = &policy["settings"];
    let status = evaluation["status"].as_str().unwrap_or_default();
    let blocking = policy["isBlocking"] == true;
    let manual = settings["manualQueueOnly"] == true || context["isExpired"] == true;
    // Azure doesn't build a draft, so nothing would ever finish this one.
    if draft && status == "queued" && context["buildId"].is_null() {
        return None;
    }
    let (progress, conclusion) = match status {
        "approved" => ("COMPLETED", "SUCCESS"),
        "rejected" | "broken" => ("COMPLETED", "FAILURE"),
        "notApplicable" => ("COMPLETED", "SKIPPED"),
        // Someone has to start this build on Azure DevOps.
        "queued" if manual && blocking => ("COMPLETED", "ACTION_REQUIRED"),
        "queued" if manual => ("COMPLETED", "SKIPPED"),
        "queued" => ("QUEUED", ""),
        _ => ("IN_PROGRESS", ""),
    };
    let name = [
        &settings["displayName"],
        &settings["defaultDisplayName"],
        &context["buildDefinitionName"],
        &settings["statusName"],
        &policy["type"]["displayName"],
    ]
    .into_iter()
    .find_map(|name| name.as_str().filter(|name| !name.trim().is_empty()))
    .unwrap_or("Policy");
    let link = context["buildId"].as_u64().and_then(|build| {
        let (project, _) = policy["url"].as_str()?.split_once("/_apis/")?;
        Some(format!("{project}/_build/results?buildId={build}"))
    });
    Some(ChangeRequestCheck {
        name: name.into(),
        status: progress.into(),
        conclusion: conclusion.into(),
        started_at: string(&evaluation["startedDate"]),
        completed_at: string(&evaluation["completedDate"]),
        details_url: link.unwrap_or_default(),
        ..Default::default()
    })
}

/// The merge strategies the target branch's policy rules out.
fn forbidden(evaluations: &[Value]) -> HashSet<&'static str> {
    const ALL: [(&str, &str); 4] = [
        ("noFastForward", "allowNoFastForward"),
        ("squash", "allowSquash"),
        ("rebase", "allowRebase"),
        ("rebaseMerge", "allowRebaseMerge"),
    ];
    let mut found = HashSet::new();
    for evaluation in evaluations {
        if !applies(evaluation, MERGE_POLICY) || evaluation["configuration"]["isBlocking"] != true {
            continue;
        }
        let settings = &evaluation["configuration"]["settings"];
        let out: Vec<_> = ALL
            .iter()
            .filter(|(_, setting)| settings[*setting] != true)
            .map(|(name, _)| *name)
            .collect();
        // One that allows nothing says it in a way not known here.
        if out.len() < ALL.len() {
            found.extend(out);
        }
    }
    found
}

fn allowed(evaluations: &[Value]) -> CodeHostInfo {
    let out = forbidden(evaluations);
    allowing(CodeHostKind::Azure, |method| match method {
        ChangeRequestMergeMethod::Squash => !out.contains("squash"),
        ChangeRequestMergeMethod::Merge => !out.contains("noFastForward"),
        ChangeRequestMergeMethod::Rebase => {
            !(out.contains("rebase") && out.contains("rebaseMerge"))
        }
    })
}

fn method(options: &Value) -> &'static str {
    match options["mergeStrategy"].as_str() {
        Some("squash") => "SQUASH",
        Some("rebase" | "rebaseMerge") => "REBASE",
        None if options["squashMerge"] == true => "SQUASH",
        _ => "MERGE",
    }
}

/// Splits threads into the conversation and those on the diff.
fn conversation(
    found: &[Value],
    url: &str,
    viewer: &str,
) -> (Vec<ChangeRequestComment>, Vec<ChangeRequestReviewThread>) {
    let mut comments = Vec::new();
    let mut threads = Vec::new();
    for thread in found.iter().filter(|thread| thread["isDeleted"] != true) {
        let id = thread["id"].to_string();
        let mapped: Vec<_> = thread["comments"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|comment| {
                // Azure writes its own events, such as votes, as comments.
                comment["commentType"] != "system"
                    && comment["isDeleted"] != true
                    && comment["content"]
                        .as_str()
                        .is_some_and(|text| !text.trim().is_empty())
            })
            .map(|comment| ChangeRequestComment {
                id: format!("{id}-{}", comment["id"]),
                url: format!("{url}?discussionId={id}"),
                reply_to: comment["parentCommentId"]
                    .as_u64()
                    .filter(|parent| *parent > 0)
                    .map(|parent| ChangeRequestCommentReference {
                        id: format!("{id}-{parent}"),
                    }),
                author: actor(&comment["author"]),
                viewer_did_author: is(&comment["author"], viewer),
                body: string(&comment["content"]),
                created_at: string(&comment["publishedDate"]),
                ..Default::default()
            })
            .collect();
        if mapped.is_empty() {
            continue;
        }
        let context = &thread["threadContext"];
        let Some(path) = context["filePath"].as_str() else {
            comments.extend(mapped);
            continue;
        };
        let (side, start, end) = if context["rightFileStart"].is_object() {
            (
                "RIGHT",
                &context["rightFileStart"],
                &context["rightFileEnd"],
            )
        } else {
            ("LEFT", &context["leftFileStart"], &context["leftFileEnd"])
        };
        let line = end["line"].as_u64().or(start["line"].as_u64());
        let first = start["line"].as_u64().filter(|first| Some(*first) != line);
        threads.push(ChangeRequestReviewThread {
            id,
            is_resolved: matches!(
                thread["status"].as_str(),
                Some("fixed" | "wontFix" | "closed" | "byDesign")
            ),
            path: path.trim_start_matches('/').into(),
            line,
            start_line: first,
            original_line: line,
            original_start_line: first,
            diff_side: side.into(),
            comments: mapped,
            ..Default::default()
        });
    }
    comments.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    (comments, threads)
}

/// One changed file: its paths and the blobs of both versions.
#[derive(Debug, Clone, PartialEq)]
struct Change {
    path: String,
    old_path: String,
    old: Option<String>,
    new: Option<String>,
}

fn change(entry: &Value) -> Option<Change> {
    let item = &entry["item"];
    if item["isFolder"] == true || item["gitObjectType"].as_str().is_some_and(|k| k != "blob") {
        return None;
    }
    let path = |value: &Value| {
        let path = value.as_str()?.trim_start_matches('/');
        (!path.is_empty()).then(|| path.to_owned())
    };
    let kind = entry["changeType"].as_str().unwrap_or_default();
    let is = |name: &str| kind.split(',').any(|part| part.trim() == name);
    // Which field names a moved file's old path depends on the server.
    let source = path(&entry["sourceServerItem"]).or(path(&entry["originalPath"]));
    let new_path = path(&item["path"]).or_else(|| source.clone())?;
    let blob = |key: &str| {
        item[key]
            .as_str()
            .filter(|id| id.len() == 40 && id.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(str::to_owned)
    };
    Some(Change {
        old_path: source.unwrap_or_else(|| new_path.clone()),
        path: new_path,
        old: blob("originalObjectId").filter(|_| !is("add")),
        new: blob("objectId").filter(|_| !is("delete")),
    })
}

/// A path as Git writes it after `a/` or `b/`.
fn quoted(side: &str, path: &str) -> String {
    if path
        .chars()
        .any(|c| c.is_control() || matches!(c, '"' | '\\'))
    {
        let escaped: String = path
            .chars()
            .map(|c| match c {
                '\n' => "\\n".into(),
                '\t' => "\\t".into(),
                '"' | '\\' => format!("\\{c}"),
                c if c.is_control() => format!("\\{:03o}", c as u32),
                c => c.to_string(),
            })
            .collect();
        format!("\"{side}{escaped}\"")
    } else {
        format!("{side}{path}")
    }
}

/// One file's change as Git prints it. `None` is a version too large to show.
fn file_diff(change: &Change, old: Option<&[u8]>, new: Option<&[u8]>) -> String {
    let (a, b) = (quoted("a/", &change.old_path), quoted("b/", &change.path));
    let mut out = format!("diff --git {a} {b}\n");
    if change.old.is_none() {
        out.push_str("new file mode 100644\n");
    } else if change.new.is_none() {
        out.push_str("deleted file mode 100644\n");
    } else if change.old_path != change.path {
        out.push_str(&format!(
            "rename from {}\nrename to {}\n",
            quoted("", &change.old_path),
            quoted("", &change.path)
        ));
    }
    let (Some(old), Some(new)) = (old, new) else {
        return out;
    };
    if old == new {
        return out;
    }
    let text = |bytes: &'_ [u8]| -> Option<String> {
        (!bytes.contains(&0)).then(|| String::from_utf8_lossy(bytes).into_owned())
    };
    let (Some(old), Some(new)) = (text(old), text(new)) else {
        out.push_str(&format!("Binary files {a} and {b} differ\n"));
        return out;
    };
    let from = if change.old.is_none() {
        "/dev/null"
    } else {
        &a
    };
    let to = if change.new.is_none() {
        "/dev/null"
    } else {
        &b
    };
    // Bounded, since comparing two unrelated large files is slow.
    let diff = similar::TextDiff::configure()
        .timeout(std::time::Duration::from_secs(2))
        .diff_lines(&old, &new);
    out.push_str(&format!("--- {from}\n+++ {to}\n"));
    out.push_str(&diff.unified_diff().context_radius(3).to_string());
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// A pull request's state at one push.
struct Iteration {
    id: u64,
    head: String,
    base: String,
}

fn iterations(found: &Value) -> Vec<Iteration> {
    let mut all: Vec<_> = found["value"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|iteration| {
            Some(Iteration {
                id: iteration["id"].as_u64()?,
                head: iteration["sourceRefCommit"]["commitId"].as_str()?.into(),
                base: iteration["commonRefCommit"]["commitId"].as_str()?.into(),
            })
        })
        .collect();
    all.sort_by_key(|iteration| iteration.id);
    all
}

impl Azure {
    async fn get(&self, path: &str) -> Answer<Value> {
        self.http.get(&versioned(path)).await
    }

    async fn send(&self, method: Method, path: &str, body: Value) -> Answer<Value> {
        self.http
            .send(method, &versioned(path), Some(&body))
            .await?
            .json()
    }

    async fn patch(&self, target: &Target, body: Value) -> Answer<()> {
        self.send(Method::PATCH, &request(target), body).await?;
        Ok(())
    }

    /// The signed-in person: their id here, and their login.
    async fn person(&self) -> Answer<(String, String)> {
        let found = self.http.get("/_apis/connectionData").await?;
        let user = &found["authenticatedUser"];
        let id = string(&user["id"]);
        let login = user["properties"]["Account"]["$value"]
            .as_str()
            .or(user["providerDisplayName"].as_str())
            .unwrap_or_default();
        // A public organization also answers someone who isn't signed in.
        if id.is_empty() || login.is_empty() || login == "Anonymous" {
            return Err(ChangeRequestError::Authentication.into());
        }
        Ok((id, login.to_owned()))
    }

    /// Every policy on the target branch, as it stands for this request.
    async fn policies(&self, target: &Target, pr: &Value) -> Answer<Vec<Value>> {
        let Some(project_id) = pr["repository"]["project"]["id"].as_str() else {
            return Ok(Vec::new());
        };
        let artifact = encode(&format!(
            "vstfs:///CodeReview/CodeReviewId/{project_id}/{}",
            target.number
        ));
        let mut all = Vec::new();
        for page in 0..10 {
            let found = self
                .http
                .get(&format!(
                    "/{}/_apis/policy/evaluations?artifactId={artifact}&$top=100&$skip={}\
                     &api-version=6.0-preview.1",
                    project(&target.repository),
                    page * 100
                ))
                .await?;
            let found = found["value"]
                .as_array()
                .cloned()
                .ok_or(ChangeRequestError::Decode)?;
            let last = found.len() < 100;
            all.extend(found);
            if last {
                break;
            }
        }
        Ok(all)
    }

    async fn changes(&self, target: &Target, iteration: u64) -> Answer<Vec<Change>> {
        let mut all = Vec::new();
        let mut skip = 0;
        loop {
            let found = self
                .get(&format!(
                    "{}/iterations/{iteration}/changes?$top=2000&$skip={skip}",
                    request(target)
                ))
                .await?;
            let entries = found["changeEntries"]
                .as_array()
                .ok_or(ChangeRequestError::Decode)?;
            all.extend(entries.iter().filter_map(change));
            match found["nextSkip"].as_u64().filter(|next| *next > skip) {
                Some(next) if next < 10_000 => skip = next,
                _ => return Ok(all),
            }
        }
    }

    /// `None` for a file too large to show.
    async fn blob(&self, repository: &str, id: Option<&str>) -> Answer<Option<Vec<u8>>> {
        let Some(id) = id else {
            return Ok(Some(Vec::new()));
        };
        let path = format!("{}/blobs/{id}?$format=octetstream", repo(repository));
        match self.http.bytes(&versioned(&path)).await {
            Ok(bytes) => Ok(Some(bytes).filter(|bytes| bytes.len() <= FILE_LIMIT)),
            Err(Failure::Refused(..) | Failure::Error(ChangeRequestError::Decode)) => Ok(None),
            Err(failure) => Err(failure),
        }
    }

    /// The unified diff of `changes`, kept under `key`: two commits' diff
    /// never changes, and making it reads every file twice.
    async fn unified(&self, repository: &str, key: String, changes: &[Change]) -> Answer<Arc<str>> {
        let kept = self
            .kept
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
            .cloned();
        if let Some(diff) = kept {
            return Ok(diff);
        }
        let mut reads = Vec::new();
        for change in changes.iter().take(FILES).cloned() {
            reads.push(async move {
                if change.old.is_some() && change.old == change.new {
                    return Ok(file_diff(&change, Some(&[]), Some(&[])));
                }
                let (old, new) = futures::try_join!(
                    self.blob(repository, change.old.as_deref()),
                    self.blob(repository, change.new.as_deref()),
                )?;
                tokio::task::spawn_blocking(move || {
                    file_diff(&change, old.as_deref(), new.as_deref())
                })
                .await
                .map_err(|_| Failure::from(ChangeRequestError::CommandFailed))
            });
        }
        let mut files = futures::stream::iter(reads).buffered(6);
        let mut out = String::new();
        while let Some(file) = files.next().await {
            let file: String = file?;
            if out.len() + file.len() > DIFF_LIMIT {
                break;
            }
            out.push_str(&file);
        }
        let diff: Arc<str> = out.into();
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        if kept.len() >= KEPT {
            kept.clear();
        }
        kept.insert(key, diff.clone());
        Ok(diff)
    }

    async fn request_diff(&self, target: &Target, iteration: &Iteration) -> Answer<Arc<str>> {
        let changes = self.changes(target, iteration.id).await?;
        let key = self.key(target, iteration);
        self.unified(&target.repository, key, &changes).await
    }

    fn key(&self, target: &Target, iteration: &Iteration) -> String {
        format!(
            "{}/{}:{}..{}",
            self.site.address(),
            target.repository,
            iteration.base,
            iteration.head
        )
    }

    /// The files of the latest push, and that push.
    async fn files(&self, target: &Target) -> Answer<(Vec<ChangeRequestFile>, Option<Iteration>)> {
        let found = self.get(&format!("{}/iterations", request(target))).await?;
        let Some(latest) = iterations(&found).pop() else {
            return Ok((Vec::new(), None));
        };
        let changes = self.changes(target, latest.id).await?;
        let counts = if changes.len() <= COUNTED_FILES {
            let key = self.key(target, &latest);
            let diff = self.unified(&target.repository, key, &changes).await?;
            split(&diff).map(count_lines).collect()
        } else {
            Vec::new()
        };
        let files = changes
            .iter()
            .enumerate()
            .map(|(index, change)| {
                let (additions, deletions) = counts.get(index).copied().unwrap_or_default();
                ChangeRequestFile {
                    path: change.path.clone(),
                    additions,
                    deletions,
                }
            })
            .collect();
        Ok((files, Some(latest)))
    }

    /// What to send to complete a request. An update replaces the options as a
    /// whole, so those already set are kept.
    async fn completion(
        &self,
        target: &Target,
        method: ChangeRequestMergeMethod,
        head: Option<&str>,
    ) -> Answer<(Value, String)> {
        let pr = self.get(&request(target)).await?;
        let now = string(&pr["lastMergeSourceCommit"]["commitId"]);
        if head.is_some_and(|head| head != now) {
            return Err(refused(HEAD_MOVED));
        }
        let strategy = match method {
            ChangeRequestMergeMethod::Squash => "squash",
            ChangeRequestMergeMethod::Merge => "noFastForward",
            ChangeRequestMergeMethod::Rebase => {
                let policies = optional(self.policies(target, &pr).await)?.unwrap_or_default();
                let out = forbidden(&policies);
                if out.contains("rebase") && !out.contains("rebaseMerge") {
                    "rebaseMerge"
                } else {
                    "rebase"
                }
            }
        };
        let mut options = match &pr["completionOptions"] {
            Value::Object(options) => options.clone(),
            _ => Default::default(),
        };
        options.retain(|name, value| !value.is_null() && name != "squashMerge");
        options.insert("mergeStrategy".into(), strategy.into());
        Ok((Value::Object(options), now))
    }

    /// Whoever `name` is in this organization.
    async fn identity(&self, name: &str) -> Answer<String> {
        // The cloud keeps people at an address of their own.
        let base = match self.site.address().strip_prefix("dev.azure.com/") {
            Some(organization) => format!("https://vssps.dev.azure.com/{organization}"),
            None => String::new(),
        };
        let found = self
            .get(&format!(
                "{base}/_apis/identities?searchFilter=General&filterValue={}",
                encode(name)
            ))
            .await?;
        let people = found["value"].as_array().map_or(&[][..], Vec::as_slice);
        let mut exact = people.iter().filter(|person| {
            [
                &person["providerDisplayName"],
                &person["properties"]["Account"]["$value"],
            ]
            .into_iter()
            .any(|known| known.as_str().is_some_and(|k| k.eq_ignore_ascii_case(name)))
        });
        let person = match (people, exact.next(), exact.next()) {
            ([], ..) => return Err(refused(format!("Azure DevOps has no one named {name}."))),
            ([only], ..) | (_, Some(only), None) => only,
            _ => {
                return Err(refused(format!(
                    "Azure DevOps has several people named {name}. Enter an email address."
                )));
            }
        };
        person["id"]
            .as_str()
            .map(str::to_owned)
            .ok_or(ChangeRequestError::Decode.into())
    }
}

/// A unified diff's files.
fn split(diff: &str) -> impl Iterator<Item = &str> {
    let mut starts: Vec<usize> = diff
        .match_indices("diff --git ")
        .map(|(at, _)| at)
        .filter(|at| *at == 0 || diff.as_bytes()[at - 1] == b'\n')
        .collect();
    starts.push(diff.len());
    (1..starts.len()).map(move |index| &diff[starts[index - 1]..starts[index]])
}

#[async_trait]
impl HostApi for Azure {
    async fn viewer(&self) -> Answer<String> {
        Ok(self.person().await?.1)
    }

    async fn stamp(&self, target: &Target) -> Answer<Value> {
        let path = request(target);
        let pr = self.get(&path).await?;
        let threads = format!("{path}/threads");
        let (threads, policies) = futures::try_join!(self.get(&threads), async {
            optional(self.policies(target, &pr).await)
        })?;
        Ok(json!([
            picked(
                &pr,
                &[
                    "title",
                    "description",
                    "status",
                    "isDraft",
                    "mergeStatus",
                    "targetRefName",
                    "autoCompleteSetBy",
                    "completionOptions",
                ],
            ),
            [
                &pr["lastMergeSourceCommit"]["commitId"],
                &pr["lastMergeTargetCommit"]["commitId"],
            ],
            each(&pr["reviewers"], &["id", "vote", "isRequired"]),
            each(&threads["value"], &["id", "status", "lastUpdatedDate"]),
            each(
                &Value::Array(policies.unwrap_or_default()),
                &["evaluationId", "status", "completedDate"],
            ),
        ]))
    }

    async fn detail(&self, target: &Target) -> Answer<ChangeRequestDetail> {
        let path = request(target);
        let pr = self.get(&path).await?;
        let threads = format!("{path}/threads");
        let commits = format!("{path}/commits?$top=250");
        let ((files, latest), (policies, threads, commits)) = futures::try_join!(
            async { Ok(optional(self.files(target).await)?.unwrap_or((Vec::new(), None))) },
            try_join3(
                async { optional(self.policies(target, &pr).await) },
                self.get(&threads),
                async { optional(self.get(&commits).await) },
            ),
        )?;
        let url = super::address::link(CodeHostKind::Azure, &self.site, target);
        let written = threads["value"].as_array().cloned().unwrap_or_default();
        let me = std::iter::once(&pr["createdBy"])
            .chain(pr["reviewers"].as_array().into_iter().flatten())
            .chain(
                written
                    .iter()
                    .filter_map(|thread| thread["comments"].as_array())
                    .flatten()
                    .map(|comment| &comment["author"]),
            )
            .find(|user| is(user, &self.viewer))
            .map(|user| actor(user).login);
        let (comments, threads) = conversation(&written, &url, &self.viewer);
        let draft = pr["isDraft"] == true;
        let checks: Option<Vec<_>> = policies
            .as_ref()
            .map(|all| all.iter().filter_map(|one| check(one, draft)).collect());
        let reviews = pr["reviewers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|reviewer| {
                let state = vote(reviewer)?;
                Some(ChangeRequestComment {
                    id: format!("{}-{state}", string(&reviewer["id"])),
                    author: actor(reviewer),
                    viewer_did_author: is(reviewer, &self.viewer),
                    state: state.into(),
                    ..Default::default()
                })
            })
            .collect();
        let head = match &latest {
            Some(latest) => latest.head.clone(),
            None => string(&pr["lastMergeSourceCommit"]["commitId"]),
        };
        Ok(ChangeRequestDetail {
            viewer_did_author: (!self.viewer.is_empty())
                .then(|| is(&pr["createdBy"], &self.viewer)),
            viewer_login: me,
            host: Some(allowed(policies.as_deref().unwrap_or_default())),
            title: string(&pr["title"]),
            body: string(&pr["description"]),
            author: actor(&pr["createdBy"]),
            base_ref_name: branch(&pr["targetRefName"]),
            base_ref_oid: latest.map_or_else(
                || string(&pr["lastMergeTargetCommit"]["commitId"]),
                |latest| latest.base,
            ),
            head_ref_name: branch(&pr["sourceRefName"]),
            head_ref_oid: head,
            head_repository: Some(ChangeRequestHeadRepository {
                name_with_owner: source(&pr).unwrap_or_else(|| target.repository.clone()),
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
            is_draft: draft,
            review_decision: match decision(&pr) {
                ChangeRequestReviewDecision::ChangesRequested => "CHANGES_REQUESTED",
                ChangeRequestReviewDecision::ReviewRequired => "REVIEW_REQUIRED",
                ChangeRequestReviewDecision::Approved => "APPROVED",
                ChangeRequestReviewDecision::Unknown => "",
            }
            .into(),
            mergeable: match mergeability(&pr) {
                ChangeRequestMergeability::Mergeable => "MERGEABLE",
                ChangeRequestMergeability::Conflicting => "CONFLICTING",
                ChangeRequestMergeability::Unknown => "UNKNOWN",
            }
            .into(),
            policy_blocked: pr["mergeStatus"] == "rejectedByPolicy",
            additions: files.iter().map(|file| file.additions).sum(),
            deletions: files.iter().map(|file| file.deletions).sum(),
            comments,
            reviews,
            review_threads: Some(threads),
            files,
            status_check_rollup: checks.unwrap_or_default(),
            commits: commits.map(|commits| {
                commits["value"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    // Azure lists the newest first.
                    .rev()
                    .map(|commit| ChangeRequestCommit {
                        oid: string(&commit["commitId"]),
                        message_headline: commit["comment"]
                            .as_str()
                            .and_then(|message| message.lines().next())
                            .unwrap_or_default()
                            .into(),
                        authored_date: string(&commit["author"]["date"]),
                        committed_date: string(&commit["committer"]["date"]),
                        authors: vec![ChangeRequestCommitAuthor {
                            login: None,
                            name: commit["author"]["name"].as_str().map(str::to_owned),
                        }],
                        additions: None,
                        deletions: None,
                    })
                    .collect()
            }),
            auto_merge_request: pr["autoCompleteSetBy"].is_object().then(|| {
                ChangeRequestAutoMerge {
                    merge_method: method(&pr["completionOptions"]).into(),
                }
            }),
            ..Default::default()
        })
    }

    async fn diff(&self, target: &Target, revisions: Option<(&str, &str)>) -> Answer<String> {
        let found = self.get(&format!("{}/iterations", request(target))).await?;
        let mut all = iterations(&found);
        let wanted = match revisions {
            Some((head, _)) => all.iter().rposition(|i| i.head == head),
            None => all.len().checked_sub(1),
        };
        let wanted = wanted.ok_or(ChangeRequestError::CommandFailed)?;
        let diff = self.request_diff(target, &all.swap_remove(wanted)).await?;
        Ok(diff.to_string())
    }

    async fn commit_diff(&self, repository: &str, oid: &str) -> Answer<String> {
        let found = self
            .get(&format!(
                "{}/commits/{oid}/changes?top=2000",
                repo(repository)
            ))
            .await?;
        let changes: Vec<_> = found["changes"]
            .as_array()
            .ok_or(ChangeRequestError::Decode)?
            .iter()
            .filter_map(change)
            .collect();
        let key = format!("{}/{repository}:{oid}", self.site.address());
        Ok(self.unified(repository, key, &changes).await?.to_string())
    }

    async fn comment(&self, target: &Target, body: &str) -> Answer<ChangeRequestComment> {
        // Without a status, or the comment would count as an open question.
        let thread = self
            .send(
                Method::POST,
                &format!("{}/threads", request(target)),
                json!({ "comments": [
                    { "parentCommentId": 0, "content": body, "commentType": "text" },
                ] }),
            )
            .await?;
        let url = super::address::link(CodeHostKind::Azure, &self.site, target);
        let (mut comments, _) = conversation(&[thread], &url, &self.viewer);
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
                let (options, head) = self.completion(target, method, head).await?;
                let body = json!({
                    "status": "completed",
                    "lastMergeSourceCommit": { "commitId": head },
                    "completionOptions": options,
                });
                let pr = self.send(Method::PATCH, &request(target), body).await?;
                left_open(&pr).map_or(Ok(()), |reason| Err(refused(reason)))
            }
            Update::EnableAutoMerge { method } => {
                let (options, _) = self.completion(target, method, head).await?;
                let (id, _) = self.person().await?;
                self.patch(
                    target,
                    json!({ "autoCompleteSetBy": { "id": id }, "completionOptions": options }),
                )
                .await
            }
            Update::DisableAutoMerge => {
                self.patch(target, json!({ "autoCompleteSetBy": { "id": NOBODY } }))
                    .await
            }
            Update::Close => self.patch(target, json!({ "status": "abandoned" })).await,
            Update::Reopen => self.patch(target, json!({ "status": "active" })).await,
            Update::MarkReady => self.patch(target, json!({ "isDraft": false })).await,
            Update::MarkDraft => self.patch(target, json!({ "isDraft": true })).await,
            Update::Edit { title, body } => {
                self.patch(target, json!({ "title": title, "description": body }))
                    .await
            }
            Update::AddReviewers { reviewers } => {
                for reviewer in reviewers {
                    let id = self.identity(&reviewer).await?;
                    self.send(
                        Method::PUT,
                        &format!("{}/reviewers/{id}", request(target)),
                        json!({ "vote": 0 }),
                    )
                    .await?;
                }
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
        let person = match filter {
            ChangeRequestFilter::Authored => Some("creatorId"),
            ChangeRequestFilter::Reviewing => Some("reviewerId"),
            _ => None,
        };
        let status = match filter {
            ChangeRequestFilter::Merged => "completed",
            ChangeRequestFilter::AllStates => "all",
            _ => "active",
        };
        let mut query = format!("searchCriteria.status={status}");
        let (viewer, _) = self.person().await?;
        if let Some(person) = person {
            query.push_str(&format!("&searchCriteria.{person}={}", encode(&viewer)));
        }
        let found = self
            .get(&format!(
                "{}/pullrequests?{query}&$top={PAGE}&$skip={}",
                repo(repository),
                (page as usize - 1) * PAGE
            ))
            .await?;
        let found = found["value"]
            .as_array()
            .ok_or(ChangeRequestError::Decode)?;
        let items = found
            .iter()
            .map(|pr| ChangeRequestListItem {
                provider: String::new(),
                author: actor(&pr["createdBy"]),
                repository: String::new(),
                head_ref_oid: string(&pr["lastMergeSourceCommit"]["commitId"]),
                ci: Default::default(),
                viewer_did_author: Some(pr["createdBy"]["id"] == viewer.as_str()),
                viewer_review_requested: Some(
                    pr["reviewers"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|reviewer| reviewer["id"] == viewer.as_str()),
                ),
                number: pr["pullRequestId"].as_u64().unwrap_or_default(),
                title: string(&pr["title"]),
                url: String::new(),
                state: state(pr),
                is_draft: pr["isDraft"] == true,
                review_decision: decision(pr),
                additions: 0,
                deletions: 0,
                mergeability: mergeability(pr),
                created_at: time(&pr["creationDate"]),
                // Azure doesn't say when a request last changed.
                updated_at: time(if pr["closedDate"].is_string() {
                    &pr["closedDate"]
                } else {
                    &pr["creationDate"]
                }),
            })
            .collect();
        Ok(Listed {
            items,
            total: None,
            more: found.len() == PAGE,
        })
    }

    async fn find(&self, repository: &str, head: &str) -> Answer<(Vec<Found>, String)> {
        let here = self.get(&repo(repository)).await?;
        let id = string(&here["id"]);
        let parent = path_of(&here["parentRepository"]);
        let mut found = Vec::new();
        for into in parent.into_iter().chain([repository.to_owned()]) {
            let requests = self
                .get(&format!(
                    "{}/pullrequests?searchCriteria.status=all&searchCriteria.sourceRefName={}\
                     &searchCriteria.sourceRepositoryId={}&$top=20",
                    repo(&into),
                    encode(&format!("refs/heads/{head}")),
                    encode(&id)
                ))
                .await;
            // A fork's parent may not be visible to this sign-in.
            let requests = optional(requests)?.unwrap_or_default();
            found.extend(
                requests["value"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|pr| {
                        let number = pr["pullRequestId"].as_u64().unwrap_or_default();
                        Found {
                            target: Target {
                                repository: into.clone(),
                                number,
                            },
                            summary: ChangeRequestSummary {
                                provider: String::new(),
                                number,
                                title: string(&pr["title"]),
                                url: String::new(),
                                state: state(pr),
                                base_ref: branch(&pr["targetRefName"]),
                                head_ref: branch(&pr["sourceRefName"]),
                                is_draft: pr["isDraft"] == true,
                                review_decision: decision(pr),
                            },
                        }
                    }),
            );
        }
        Ok((found, branch(&here["defaultBranch"])))
    }

    async fn create(&self, request: &NewPullRequest<'_>) -> Answer<Target> {
        let source = self.get(&repo(request.head_repository)).await?;
        let name = format!("refs/heads/{}", request.head_branch);
        let refs = self
            .get(&format!(
                "{}/refs?filter={}",
                repo(request.head_repository),
                encode(&format!("heads/{}", request.head_branch))
            ))
            .await?;
        // The filter matches the start of a name.
        let pushed =
            refs["value"].as_array().into_iter().flatten().any(|found| {
                found["name"] == name.as_str() && found["objectId"] == request.head_sha
            });
        if !pushed {
            return Err(not_pushed("Azure DevOps"));
        }
        let repository = request
            .base_repository
            .map(str::to_owned)
            .or_else(|| path_of(&source["parentRepository"]))
            .unwrap_or_else(|| request.head_repository.to_owned());
        let fork = !repository.eq_ignore_ascii_case(request.head_repository);
        let base = if !request.base.trim().is_empty() {
            request.base.to_owned()
        } else if fork {
            branch(&self.get(&repo(&repository)).await?["defaultBranch"])
        } else {
            branch(&source["defaultBranch"])
        };
        let mut body = json!({
            "sourceRefName": name,
            "targetRefName": format!("refs/heads/{base}"),
            "title": request.title,
            "description": request.body,
            "isDraft": request.draft,
        });
        if fork {
            body["forkSource"] = json!({ "repository": { "id": source["id"] } });
        }
        let created = self
            .send(
                Method::POST,
                &format!("{}/pullrequests", repo(&repository)),
                body,
            )
            .await?;
        Ok(Target {
            repository,
            number: created["pullRequestId"]
                .as_u64()
                .ok_or(ChangeRequestError::Decode)?,
        })
    }

    async fn log(&self, target: &Target, check: &ChangeRequestCheck) -> Answer<Option<String>> {
        let Some(build) = check
            .details_url
            .rsplit_once("/_build/results?buildId=")
            .and_then(|(_, id)| id.parse::<u64>().ok())
        else {
            return Ok(None);
        };
        let path = format!(
            "/{}/_apis/build/builds/{build}",
            project(&target.repository)
        );
        let timeline = self.get(&format!("{path}/timeline")).await?;
        let failed = timeline["records"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|record| record["result"] == "failed" && record["type"] == "Task");
        let mut logs = String::new();
        for record in failed.take(3) {
            let Some(id) = record["log"]["id"].as_u64() else {
                continue;
            };
            let log = self
                .http
                .text(&versioned(&format!("{path}/logs/{id}?$format=text")))
                .await;
            if let Some(log) = optional(log)? {
                let name = record["name"].as_str().unwrap_or("Step");
                logs.push_str(&format!("{name}\n{}\n", log.trim_end()));
            }
        }
        Ok((!logs.is_empty()).then_some(logs))
    }
}

/// `Project/repo` as addresses write it.
fn path_of(repository: &Value) -> Option<String> {
    let project = repository["project"]["name"].as_str()?;
    let name = repository["name"].as_str()?;
    Some(format!("{}/{}", encode(project), encode(name)))
}

/// The fork a request comes from.
fn source(pr: &Value) -> Option<String> {
    path_of(&pr["forkSource"]["repository"])
}
