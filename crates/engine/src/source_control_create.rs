//! Explicit PR creation uses JSON stdin and checks the published source revision.
use super::*;
use serde_json::{Value, json};

/// A published branch to open as a pull request.
pub(crate) struct NewPullRequest<'a> {
    pub(crate) head_repository: &'a str,
    pub(crate) head_branch: &'a str,
    pub(crate) head_sha: &'a str,
    pub(crate) title: &'a str,
    pub(crate) body: &'a str,
    /// Empty for the target repository's default branch.
    pub(crate) base: &'a str,
    /// `None` for the head repository's parent, or itself when it isn't a fork.
    pub(crate) base_repository: Option<&'a str>,
    pub(crate) draft: bool,
}

impl GitHubCli {
    async fn creation_read(&self, endpoint: String) -> Result<Value, ChangeRequestError> {
        if let Some(client) = self.direct_http() {
            let path = endpoint
                .strip_prefix("https://api.github.com/")
                .unwrap_or(&endpoint);
            let resp = client
                .rest_get_conditional(path, "application/vnd.github+json", true)
                .await?;
            return serde_json::from_str(&resp.body).map_err(|_| ChangeRequestError::Decode);
        }
        let result = self
            .runner
            .run(ProcessRequest {
                args: vec!["api".into(), endpoint],
                ..github_request()
            })
            .await
            .map_err(classify_run_error)?;
        if !result.success {
            return Err(classify_github_failure(&result.stderr));
        }
        if result.stdout_truncated {
            return Err(ChangeRequestError::Decode);
        }
        serde_json::from_slice(&result.stdout).map_err(|_| ChangeRequestError::Decode)
    }
    /// Preflight check for routing a same-repository pull request through Zuse Cloud's
    /// GitHub App endpoint: resolves forks' parent repo and verifies that the published
    /// remote branch tip matches `head_sha`. Returns `Some((canonical_repo, base_branch))`
    /// only when the effective target is the same repository and the remote SHA matches.
    pub(crate) async fn preflight_same_repo_pull_request(
        &self,
        head_repository: &str,
        head_branch: &str,
        head_sha: &str,
        base: &str,
        base_repository: Option<&str>,
    ) -> Option<(String, String)> {
        if !valid_pr_repository(head_repository)
            || base_repository.is_some_and(|r| !valid_pr_repository(r))
            || !zuse_protocol::change_request_assessment::valid_head_oid(head_sha)
            || head_branch.is_empty()
            || head_branch.len() > 255
            || base.len() > 255
        {
            return None;
        }
        let head_info = self
            .creation_read(format!("repos/{head_repository}"))
            .await
            .ok()?;
        let head_repo = head_info["full_name"]
            .as_str()
            .filter(|r| valid_pr_repository(r))?;
        let target = base_repository
            .or_else(|| head_info["parent"]["full_name"].as_str())
            .unwrap_or(head_repo);
        if !head_repo.eq_ignore_ascii_case(target) {
            return None;
        }
        let resolved_base = if base.trim().is_empty() {
            head_info["default_branch"]
                .as_str()
                .filter(|b| !b.is_empty())?
        } else {
            base
        };
        let mut branch_url = reqwest::Url::parse(&format!(
            "https://api.github.com/repos/{head_repo}/branches/"
        ))
        .ok()?;
        branch_url
            .path_segments_mut()
            .ok()?
            .pop_if_empty()
            .push(head_branch);
        let branch = self.creation_read(branch_url.to_string()).await.ok()?;
        if branch["commit"]["sha"].as_str() != Some(head_sha) {
            return None;
        }
        Some((head_repo.to_owned(), resolved_base.to_owned()))
    }

    pub(crate) async fn create_pull_request(
        &self,
        request: NewPullRequest<'_>,
    ) -> Result<String, ChangeRequestError> {
        let NewPullRequest {
            head_repository,
            head_branch,
            head_sha,
            title,
            body,
            base,
            base_repository,
            draft,
        } = request;
        if !valid_pr_repository(head_repository)
            || base_repository.is_some_and(|r| !valid_pr_repository(r))
            || title.trim().is_empty()
            || title.chars().count() > 256
            || body.len() > 60000
            || [title, body, base, head_branch]
                .iter()
                .any(|v| v.as_bytes().contains(&0))
            || !zuse_protocol::change_request_assessment::valid_head_oid(head_sha)
            || head_branch.is_empty()
            || head_branch.len() > 255
            || base.len() > 255
        {
            return Err(ChangeRequestError::Decode);
        }
        let head_info = self
            .creation_read(format!("repos/{head_repository}"))
            .await?;
        let head_repo = head_info["full_name"]
            .as_str()
            .filter(|r| valid_pr_repository(r))
            .ok_or(ChangeRequestError::Decode)?;
        let target = base_repository
            .or_else(|| head_info["parent"]["full_name"].as_str())
            .unwrap_or(head_repo);
        if !valid_pr_repository(target) {
            return Err(ChangeRequestError::Decode);
        }
        let target_info = if target.eq_ignore_ascii_case(head_repo) {
            head_info.clone()
        } else {
            self.creation_read(format!("repos/{target}")).await?
        };
        let target_repo = target_info["full_name"]
            .as_str()
            .filter(|r| valid_pr_repository(r))
            .ok_or(ChangeRequestError::Decode)?;
        let base = if base.trim().is_empty() {
            target_info["default_branch"]
                .as_str()
                .filter(|b| !b.is_empty())
                .ok_or(ChangeRequestError::Decode)?
        } else {
            base
        };
        let mut branch_url = reqwest::Url::parse(&format!(
            "https://api.github.com/repos/{head_repo}/branches/"
        ))
        .map_err(|_| ChangeRequestError::Decode)?;
        branch_url
            .path_segments_mut()
            .map_err(|_| ChangeRequestError::Decode)?
            .pop_if_empty()
            .push(head_branch);
        let branch = self.creation_read(branch_url.to_string()).await?;
        if branch["commit"]["sha"].as_str() != Some(head_sha) {
            return Err(ChangeRequestError::RepositoryUnavailable);
        }
        let cross = !head_repo.eq_ignore_ascii_case(target_repo);
        let payload = if cross {
            let (owner, repo_name) = head_repo
                .split_once('/')
                .filter(|(o, r)| !o.is_empty() && !r.is_empty())
                .ok_or(ChangeRequestError::Decode)?;
            json!({
                "title": title,
                "body": body,
                "base": base,
                "head": format!("{owner}:{head_branch}"),
                "head_repo": repo_name,
                "draft": draft,
            })
        } else {
            json!({
                "title": title,
                "body": body,
                "base": base,
                "head": head_branch,
                "draft": draft,
            })
        };
        let result: Value = if let Some(client) = self.direct_http() {
            let resp = client
                .rest_write_json(
                    reqwest::Method::POST,
                    &format!("repos/{target_repo}/pulls"),
                    &payload,
                    true,
                )
                .await;
            client
                .invalidate_etags(&format!("repos/{target_repo}/pulls"))
                .await;
            let mut cache = self.pr_cache.lock().await;
            cache.entries.clear();
            cache.in_flight.clear();
            drop(cache);
            let resp = resp?;
            serde_json::from_str(&resp.body).map_err(|_| ChangeRequestError::Decode)?
        } else {
            let result = self
                .runner
                .run(ProcessRequest {
                    args: vec![
                        "api".into(),
                        "--method".into(),
                        "POST".into(),
                        format!("repos/{target_repo}/pulls"),
                        "--input".into(),
                        "-".into(),
                    ],
                    stdin: Some(
                        serde_json::to_vec(&payload).map_err(|_| ChangeRequestError::Decode)?,
                    ),
                    ..github_request()
                })
                .await;
            // The attempt may have succeeded despite an unreadable receipt. Do not
            // leave an older detail read available as evidence that nothing happened.
            let mut cache = self.pr_cache.lock().await;
            cache.entries.clear();
            cache.in_flight.clear();
            drop(cache);
            let result = result.map_err(classify_run_error)?;
            if !result.success {
                return Err(classify_github_failure(&result.stderr));
            }
            if result.stdout_truncated {
                return Err(ChangeRequestError::Decode);
            }
            serde_json::from_slice(&result.stdout).map_err(|_| ChangeRequestError::Decode)?
        };
        let url = validated_pull_request_url(
            result["html_url"]
                .as_str()
                .ok_or(ChangeRequestError::Decode)?,
        )?;
        let expected = format!("https://github.com/{target_repo}/pull/");
        if !url
            .to_ascii_lowercase()
            .starts_with(&expected.to_ascii_lowercase())
            || result["head"]["sha"].as_str() != Some(head_sha)
        {
            return Err(ChangeRequestError::Decode);
        }
        Ok(url)
    }
}
