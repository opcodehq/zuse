//! Bounded CI reads share the source-control process runner and its deadlines.
use super::*;
use zuse_protocol::{
    ChangeRequestDetail,
    change_request_assessment::{check_failed, check_status},
};

impl GitHubCli {
    /// What keeps a repair from starting in this checkout, in words for the
    /// person waiting for it. `None` when it is clean and on the exact commit.
    /// No checkout, fetch or push is performed.
    pub(crate) async fn ci_checkout_block(
        &self,
        cwd: &Path,
        branch: &str,
        sha: &str,
        repository: &str,
    ) -> Option<String> {
        let git = GitCheckoutInspector::new(self.runner.clone());
        if git.git(cwd, &["branch", "--show-current"]).await.as_deref() != Some(branch) {
            return Some(format!("Waiting for {branch} to be checked out"));
        }
        if git.git(cwd, &["rev-parse", "HEAD"]).await.as_deref() != Some(sha) {
            return Some("Waiting: commits here differ from the PR".into());
        }
        if git.git(cwd, &["status", "--porcelain"]).await.as_deref() != Some("") {
            return Some("Waiting for uncommitted changes".into());
        }
        let elsewhere = Some(format!("Waiting: this branch pushes outside {repository}"));
        let push_key = format!("branch.{branch}.pushRemote");
        let remote_key = format!("branch.{branch}.remote");
        let remote = match git.git(cwd, &["config", "--get", &push_key]).await {
            Some(remote) => remote,
            None => match git
                .git(cwd, &["config", "--get", "remote.pushDefault"])
                .await
            {
                Some(remote) => remote,
                None => git
                    .git(cwd, &["config", "--get", &remote_key])
                    .await
                    .unwrap_or_else(|| "origin".into()),
            },
        };
        let Some(urls) = git
            .git(cwd, &["remote", "get-url", "--push", "--all", &remote])
            .await
        else {
            return elsewhere;
        };
        // A normal push can publish to multiple push URLs. Admit one exact
        // GitHub source repository only, including fork PRs.
        let matches = urls.lines().count() == 1
            && parse_git_remote(&urls).is_some_and(|remote| {
                remote.host == "github.com"
                    && format!("{}/{}", remote.owner, remote.repository)
                        .eq_ignore_ascii_case(repository)
            });
        if matches { None } else { elsewhere }
    }

    /// Failed logs are untrusted context. Never execute URLs or interpolate shell text.
    pub(crate) async fn ci_failure_logs(
        &self,
        detail: &ChangeRequestDetail,
    ) -> Result<String, ChangeRequestError> {
        let canonical = validated_pull_request_url(&detail.url)?;
        let parsed = reqwest::Url::parse(&canonical).map_err(|_| ChangeRequestError::Decode)?;
        let parts: Vec<_> = parsed.path().trim_matches('/').split('/').collect();
        let repository = format!("{}/{}", parts[0], parts[1]);
        let mut logs = String::new();
        let failures: Vec<_> = detail
            .status_check_rollup
            .iter()
            .filter(|c| check_failed(&check_status(c)))
            .collect();
        for check in failures.iter().take(8) {
            let name = if check.name.is_empty() {
                &check.context
            } else {
                &check.name
            };
            logs.push_str(&format!("\nCheck: {name}\n"));
            let link = if check.details_url.is_empty() {
                &check.target_url
            } else {
                &check.details_url
            };
            let target = action_ids(link, &repository)
                .map(|ids| (repository.clone(), ids))
                .or_else(|| {
                    let head = detail.head_repository.as_ref()?;
                    if !valid_pr_repository(&head.name_with_owner) {
                        return None;
                    }
                    action_ids(link, &head.name_with_owner)
                        .map(|ids| (head.name_with_owner.clone(), ids))
                });
            let Some((log_repository, (run, job))) = target else {
                logs.push_str(
                    "No GitHub Actions log is available; inspect this check's provider manually.\n",
                );
                continue;
            };
            let mut args = vec![
                "run".into(),
                "view".into(),
                run,
                "--repo".into(),
                log_repository,
                "--log-failed".into(),
            ];
            if let Some(job) = job {
                args.extend(["--job".into(), job]);
            }
            let output = self
                .runner
                .run(ProcessRequest {
                    args,
                    output_limit: 48 * 1024,
                    ..github_request()
                })
                .await
                .map_err(classify_run_error)?;
            if !output.success {
                let error = classify_github_failure(&output.stderr);
                if error == ChangeRequestError::CommandFailed {
                    // Jobs can fail before producing logs (for example a
                    // workflow startup or infrastructure failure). Let the
                    // agent inspect the check and explain the blocker.
                    logs.push_str("Logs unavailable for this failed check. Inspect the job metadata, workflow configuration and provider availability before changing code.\n");
                    continue;
                }
                return Err(error);
            }
            logs.push_str(&String::from_utf8_lossy(&output.stdout));
            if output.stdout_truncated {
                logs.push_str("\n[Log truncated at 48 KiB]\n");
            }
        }
        if failures.len() > 8 {
            logs.push_str(
                "\n[Additional failures omitted; retrieve remaining logs before fixing.]\n",
            );
        }
        Ok(logs)
    }
}

fn action_ids(link: &str, repository: &str) -> Option<(String, Option<String>)> {
    let url = reqwest::Url::parse(link).ok()?;
    if url.scheme() != "https"
        || url.host_str() != Some("github.com")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    let parts: Vec<_> = url.path().trim_matches('/').split('/').collect();
    if parts.len() != 5 && parts.len() != 7 {
        return None;
    }
    if format!("{}/{}", parts[0], parts[1]) != repository || parts[2..4] != ["actions", "runs"] {
        return None;
    }
    let numeric = |v: &str| !v.is_empty() && v.len() <= 20 && v.bytes().all(|b| b.is_ascii_digit());
    if !numeric(parts[4]) {
        return None;
    }
    let job = if parts.len() == 7 {
        if parts[5] != "job" || !numeric(parts[6]) {
            return None;
        }
        Some(parts[6].to_owned())
    } else {
        None
    };
    Some((parts[4].to_owned(), job))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    struct ScriptedRunner {
        requests: Mutex<Vec<ProcessRequest>>,
        responses: Mutex<std::collections::VecDeque<ProcessOutput>>,
    }
    #[async_trait]
    impl ProcessRunner for ScriptedRunner {
        async fn run(&self, request: ProcessRequest) -> Result<ProcessOutput, ProcessRunError> {
            self.requests.lock().unwrap().push(request);
            Ok(self
                .responses
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected process"))
        }
    }
    #[tokio::test]
    async fn automatic_repairs_require_one_matching_push_repository() {
        let output = |value: &str| ProcessOutput {
            success: true,
            stdout: value.as_bytes().to_vec(),
            stderr: vec![],
            stdout_truncated: false,
        };
        for (urls, allowed) in [
            ("git@github.com:example/project.git", true),
            ("git@github.com:other/project.git", false),
            (
                "git@github.com:example/project.git\ngit@github.com:other/project.git",
                false,
            ),
        ] {
            let runner = Arc::new(ScriptedRunner {
                requests: Mutex::new(vec![]),
                responses: Mutex::new(
                    [
                        output("fix-ci"),
                        output(&"a".repeat(40)),
                        output(""),
                        output("origin"),
                        output(urls),
                    ]
                    .into(),
                ),
            });
            let github = GitHubCli {
                runner: runner.clone(),
                ..GitHubCli::new()
            };
            assert_eq!(
                github
                    .ci_checkout_block(
                        Path::new("/checkout"),
                        "fix-ci",
                        &"a".repeat(40),
                        "example/project"
                    )
                    .await
                    .is_none(),
                allowed
            );
            let calls = runner.requests.lock().unwrap();
            assert_eq!(
                calls[4].args,
                ["remote", "get-url", "--push", "--all", "origin"]
            );
            assert!(calls.iter().all(|request| {
                request.program == "git"
                    && !request
                        .args
                        .iter()
                        .any(|arg| arg == "push" || arg == "fetch")
            }));
        }
    }
}
