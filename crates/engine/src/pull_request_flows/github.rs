//! The GitHub reads and writes that stacks and the merge queue need. Stacks
//! follow GitHub's own model: `repos/…/stacks` lists a stack bottom first.
use super::super::*;
use serde_json::{Value, json};
use zuse_protocol::{ChangeRequestDetail, ChangeRequestMergeMethod, ChangeRequestUpdate};

type Result<T> = std::result::Result<T, ChangeRequestError>;

/// How two branches relate, as GitHub sees them now.
pub(super) struct Comparison {
    /// Commits the base has and the head doesn't.
    pub behind: u64,
    /// Commits the head has and the base doesn't.
    pub ahead: u64,
    pub base_sha: String,
}

/// A pull request another one was based on.
pub(super) struct Pull {
    pub number: u64,
    pub open: bool,
    /// An earlier pull request from the same branch already merged.
    pub reused: bool,
    pub merged: bool,
    /// The repository won't merge it until its branch has the latest base.
    pub outdated: bool,
    pub base: String,
    pub head: String,
    /// Its branch is in this repository, not in a fork.
    pub own_branch: bool,
    /// GitHub's stack number, when it is linked into one.
    pub stack: Option<u64>,
    pub default_branch: String,
}

#[derive(Default)]
pub(super) struct GithubQueue {
    pub enabled: bool,
    pub entry: Option<(String, Option<usize>)>,
    pub auto_merge: bool,
    pub id: String,
    /// How the repository merges unless told otherwise.
    pub method: Option<ChangeRequestMergeMethod>,
}

fn encode(part: &str) -> String {
    part.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            b => format!("%{b:02X}"),
        })
        .collect()
}

/// Names that only shared branches carry, for a new one nothing merged into yet.
fn names_a_base(branch: &str) -> bool {
    let name = branch.to_ascii_lowercase();
    matches!(
        name.as_str(),
        "main" | "master" | "trunk" | "develop" | "development" | "dev" | "staging" | "next"
    ) || name.starts_with("release/")
        || name.starts_with("releases/")
}

fn pull(value: &Value) -> Option<Pull> {
    Some(Pull {
        number: value["number"].as_u64()?,
        open: value["state"].as_str() == Some("open"),
        reused: false,
        merged: value["merged_at"].is_string(),
        outdated: value["mergeable_state"].as_str() == Some("behind"),
        base: value["base"]["ref"].as_str()?.to_owned(),
        head: value["head"]["ref"].as_str()?.to_owned(),
        own_branch: value["head"]["repo"]["full_name"].is_string()
            && value["head"]["repo"]["full_name"] == value["base"]["repo"]["full_name"],
        stack: value["stack"]["number"].as_u64(),
        default_branch: value["base"]["repo"]["default_branch"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
    })
}

impl GitHubCli {
    async fn flow_get(&self, endpoint: String) -> Result<Value> {
        match self.stack_api(vec![endpoint], None, GITHUB_TIMEOUT).await? {
            (true, value) => Ok(value),
            (false, _) => Err(ChangeRequestError::CommandFailed),
        }
    }

    /// A write; `Ok(Some(reason))` when GitHub refused it.
    async fn flow_write(
        &self,
        method: &str,
        endpoint: String,
        body: Value,
    ) -> Result<Option<String>> {
        let args = ["--method", method, &endpoint, "--input", "-"]
            .map(str::to_owned)
            .to_vec();
        let (ok, value) = self.stack_api(args, Some(&body), GITHUB_TIMEOUT).await?;
        Ok((!ok).then(|| github_refusal(value["message"].as_str().unwrap_or_default().as_bytes())))
    }

    /// Read which pull requests are open again, without disturbing anything
    /// else that is cached or watched.
    pub(super) async fn flow_reread(&self, repository: &str) {
        self.repo_metadata_cache
            .lock()
            .await
            .remove(&repository.to_ascii_lowercase());
    }

    /// After a write: what was read before it, here and in every open view.
    pub(super) async fn flow_forget(&self, repository: &str) {
        self.invalidate_pr_cache().await;
        self.flow_reread(repository).await;
        self.invalidate_watches();
    }

    pub(super) async fn flow_detail(
        &self,
        url: &str,
    ) -> std::result::Result<ChangeRequestDetail, ChangeRequestError> {
        serde_json::from_value(self.uncached_summary(url).await?)
            .map_err(|_| ChangeRequestError::Decode)
    }

    /// `base` is a branch, read at its current tip; `head` a branch or commit.
    pub(super) async fn flow_compare(
        &self,
        repository: &str,
        base: &str,
        head: &str,
    ) -> Result<Comparison> {
        let value = self
            .flow_get(format!(
                "repos/{repository}/compare/{}...{}?per_page=1",
                encode(base),
                encode(head)
            ))
            .await?;
        Ok(Comparison {
            behind: value["behind_by"]
                .as_u64()
                .ok_or(ChangeRequestError::Decode)?,
            ahead: value["ahead_by"]
                .as_u64()
                .ok_or(ChangeRequestError::Decode)?,
            base_sha: value["base_commit"]["sha"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        })
    }

    pub(super) async fn flow_pull(&self, repository: &str, number: u64) -> Result<Pull> {
        let value = self
            .flow_get(format!("repos/{repository}/pulls/{number}"))
            .await?;
        pull(&value).ok_or(ChangeRequestError::Decode)
    }

    /// The pull request that owns `branch`: an open one, else the newest.
    pub(super) async fn flow_owner(&self, repository: &str, branch: &str) -> Result<Option<Pull>> {
        let owner = repository.split('/').next().unwrap_or_default();
        let value = self
            .flow_get(format!(
                "repos/{repository}/pulls?state=all&per_page=20&head={}:{}",
                encode(owner),
                encode(branch)
            ))
            .await?;
        let mut pulls: Vec<_> = value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(pull)
            .collect();
        pulls.sort_by_key(|pr| (pr.open, pr.number));
        let newest = pulls.pop();
        Ok(newest.map(|mut pr| {
            pr.reused = pulls.iter().any(|older| older.merged);
            pr
        }))
    }

    /// Whether `branch` outlives `owner`, the pull request opened from it, as
    /// `develop` outlives a release into `main`. Other work lands on such a
    /// branch, so it is a base, never a part of a stack to rewrite.
    pub(super) async fn flow_long_lived(
        &self,
        repository: &str,
        branch: &str,
        owner: &Pull,
    ) -> Result<bool> {
        if owner.open {
            // GitHub itself says it is one of a stack.
            if owner.stack.is_some() {
                return Ok(false);
            }
            if owner.reused || names_a_base(branch) {
                return Ok(true);
            }
        }
        let value = self
            .flow_get(format!(
                "repos/{repository}/pulls?state=closed&per_page=20&base={}",
                encode(branch)
            ))
            .await?;
        Ok(value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(pull)
            .any(|pr| pr.merged))
    }

    pub(super) async fn flow_set_base(
        &self,
        repository: &str,
        number: u64,
        base: &str,
    ) -> Result<Option<String>> {
        self.flow_write(
            "PATCH",
            format!("repos/{repository}/pulls/{number}"),
            json!({ "base": base }),
        )
        .await
    }

    /// Open a draft pull request for a branch of this repository. The inner
    /// error is GitHub's reason not to.
    pub(super) async fn flow_open(
        &self,
        repository: &str,
        title: &str,
        head: &str,
        base: &str,
    ) -> Result<std::result::Result<String, String>> {
        let body = json!({ "title": title, "body": "", "head": head, "base": base, "draft": true });
        let args = [
            "--method",
            "POST",
            &format!("repos/{repository}/pulls"),
            "--input",
            "-",
        ]
        .map(str::to_owned)
        .to_vec();
        let (ok, value) = self.stack_api(args, Some(&body), GITHUB_TIMEOUT).await?;
        if ok {
            let url = value["html_url"].as_str();
            return validated_pull_request_url(url.unwrap_or_default()).map(Ok);
        }
        // "Validation Failed" says less than what failed.
        let errors = value["errors"].as_array().into_iter().flatten();
        let reason = errors
            .filter_map(|error| error["message"].as_str())
            .chain(value["message"].as_str())
            .next();
        Ok(Err(github_refusal(reason.unwrap_or_default().as_bytes())))
    }

    /// Link pull requests (bottom first) into a stack on GitHub, extending the
    /// one the lower ones are already in. Repositories without stacks refuse.
    pub(super) async fn flow_link(&self, repository: &str, numbers: &[u64]) -> Result<()> {
        let mut stack = None;
        for number in numbers {
            if let Some(found) = self.flow_pull(repository, *number).await?.stack {
                stack = Some(found);
            }
        }
        let refused = match stack {
            None => {
                self.flow_write(
                    "POST",
                    format!("repos/{repository}/stacks"),
                    json!({ "pull_requests": numbers }),
                )
                .await?
            }
            Some(stack) => {
                let value = self
                    .flow_get(format!("repos/{repository}/stacks/{stack}"))
                    .await?;
                let known: Vec<u64> = value["pull_requests"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|pr| pr["number"].as_u64())
                    .collect();
                let new: Vec<u64> = numbers
                    .iter()
                    .copied()
                    .filter(|n| !known.contains(n))
                    .collect();
                if new.is_empty() {
                    return Ok(());
                }
                self.flow_write(
                    "POST",
                    format!("repos/{repository}/stacks/{stack}/add"),
                    json!({ "pull_requests": new }),
                )
                .await?
            }
        };
        match refused {
            None => Ok(()),
            Some(_) => Err(ChangeRequestError::CommandFailed),
        }
    }

    /// `gh` with its refusal as text, like the merge itself.
    async fn flow_command(&self, args: Vec<String>) -> Result<Option<String>> {
        let output = self
            .runner
            .run(ProcessRequest {
                args,
                ..github_request()
            })
            .await
            .map_err(classify_run_error)?;
        if output.success {
            return Ok(None);
        }
        match classify_github_failure(&output.stderr) {
            ChangeRequestError::CommandFailed => Ok(Some(github_refusal(&output.stderr))),
            error => Err(error),
        }
    }

    /// Merge its base into a pull request on GitHub, unless its branch is no
    /// longer at `head`. Rewrites nothing. `gh pr update-branch` does the same
    /// but is missing from the `gh` that Ubuntu 24.04 ships.
    pub(super) async fn flow_update_branch(
        &self,
        repository: &str,
        number: u64,
        head: &str,
    ) -> Result<Option<String>> {
        self.flow_command(vec![
            "api".into(),
            "--method".into(),
            "PUT".into(),
            format!("repos/{repository}/pulls/{number}/update-branch"),
            "-f".into(),
            format!("expected_head_sha={head}"),
        ])
        .await
    }

    pub(super) async fn flow_merge(
        &self,
        url: &str,
        method: ChangeRequestMergeMethod,
        head: &str,
    ) -> Result<Option<String>> {
        self.update_pull_request_at_head(url, ChangeRequestUpdate::Merge { method }, Some(head))
            .await
    }

    /// GitHub's own merge queue for this pull request's base branch.
    pub(super) async fn flow_queue(&self, url: &str) -> Result<GithubQueue> {
        let (owner, name, number) =
            parse_pr_url_parts(url).ok_or(ChangeRequestError::UnsupportedRepository)?;
        let query = "query($owner: String!, $name: String!, $number: Int!) { repository(owner: $owner, name: $name) { viewerDefaultMergeMethod pullRequest(number: $number) { id isMergeQueueEnabled autoMergeRequest { enabledAt } mergeQueueEntry { state position } } } }";
        let (ok, value) = self
            .stack_api(
                vec![
                    "graphql".into(),
                    "-f".into(),
                    format!("query={query}"),
                    "-f".into(),
                    format!("owner={owner}"),
                    "-f".into(),
                    format!("name={name}"),
                    "-F".into(),
                    format!("number={number}"),
                ],
                None,
                GITHUB_TIMEOUT,
            )
            .await?;
        let pr = &value["data"]["repository"]["pullRequest"];
        if !ok || !pr.is_object() {
            return Err(ChangeRequestError::CommandFailed);
        }
        Ok(GithubQueue {
            enabled: pr["isMergeQueueEnabled"].as_bool().unwrap_or(false),
            entry: pr["mergeQueueEntry"]["state"].as_str().map(|state| {
                (
                    state.to_owned(),
                    pr["mergeQueueEntry"]["position"]
                        .as_u64()
                        .map(|n| n as usize),
                )
            }),
            auto_merge: pr["autoMergeRequest"].is_object(),
            id: pr["id"].as_str().unwrap_or_default().to_owned(),
            method: match value["data"]["repository"]["viewerDefaultMergeMethod"].as_str() {
                Some("SQUASH") => Some(ChangeRequestMergeMethod::Squash),
                Some("MERGE") => Some(ChangeRequestMergeMethod::Merge),
                Some("REBASE") => Some(ChangeRequestMergeMethod::Rebase),
                _ => None,
            },
        })
    }

    /// Hand a pull request to GitHub's queue: `gh` adds it when it is ready,
    /// or has GitHub add it once its checks pass. The queue picks the method.
    pub(super) async fn flow_enqueue(
        &self,
        url: &str,
        method: ChangeRequestMergeMethod,
        head: &str,
    ) -> Result<Option<String>> {
        let args = ["pr", "merge", url, "--match-head-commit", head]
            .map(str::to_owned)
            .to_vec();
        let output = self
            .runner
            .run(ProcessRequest {
                args,
                ..github_request()
            })
            .await
            .map_err(classify_run_error)?;
        if output.success {
            return Ok(None);
        }
        if stack_merge::needs_stack_merge(&output.stderr) {
            return self.merge_stacked(url, method, Some(head)).await;
        }
        match classify_github_failure(&output.stderr) {
            ChangeRequestError::CommandFailed => Ok(Some(github_refusal(&output.stderr))),
            error => Err(error),
        }
    }

    pub(super) async fn flow_dequeue(&self, url: &str) -> Result<Option<String>> {
        let queue = self.flow_queue(url).await?;
        if queue.entry.is_some() {
            return self
                .flow_command(vec![
                    "api".into(),
                    "graphql".into(),
                    "-f".into(),
                    "query=mutation($id: ID!) { dequeuePullRequest(input: { id: $id }) { clientMutationId } }".into(),
                    "-f".into(),
                    format!("id={}", queue.id),
                ])
                .await;
        }
        if queue.auto_merge {
            return self
                .update_pull_request(url, ChangeRequestUpdate::DisableAutoMerge)
                .await;
        }
        Ok(None)
    }

    /// The remote of the checkout at `root` that is `repository`.
    pub(super) async fn flow_remote(&self, root: &Path, repository: &str) -> Option<String> {
        let resolver = ChangeRequestResolver::new().with_github(self.clone());
        let remotes = resolver.inspector.git_optional(root, &["remote"]).await?;
        for name in remotes.lines().filter(|name| !name.is_empty()) {
            let Some(remote) = resolver
                .inspector
                .git_optional(root, &["config", "--get", &format!("remote.{name}.url")])
                .await
            else {
                continue;
            };
            if let Some(slug) = resolver.github_slug(&remote).await
                && (slug.eq_ignore_ascii_case(repository)
                    || self
                        .canonical_repository(&slug)
                        .await
                        .is_some_and(|name| name.eq_ignore_ascii_case(repository)))
            {
                return Some(name.to_owned());
            }
        }
        None
    }
}
