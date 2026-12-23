//! Merging a pull request that belongs to a GitHub stack. GitHub refuses the
//! ordinary merge for these and only takes its asynchronous one, which also
//! merges every open pull request below.

use serde_json::Value;

use super::*;

/// The whole merge has to answer inside a relayed call's 30 seconds.
const MERGE_WAIT: Duration = Duration::from_secs(12);
const POLL_INTERVAL: Duration = Duration::from_secs(1);
const POLL_TIMEOUT: Duration = Duration::from_secs(5);
const STILL_MERGING: &str =
    "GitHub is still merging this pull request. Refresh in a moment to see the result.";

/// Whether `gh pr merge` was refused only because the pull request is stacked.
/// `gh` names the mutation, so a refused auto-merge never becomes a merge now.
pub(super) fn needs_stack_merge(stderr: &[u8]) -> bool {
    let stderr = String::from_utf8_lossy(stderr);
    stderr.contains("part of a stack") && stderr.contains("(mergePullRequest)")
}

/// The open pull requests below `number`; `None` when it isn't in the stack.
/// GitHub lists a stack bottom first and keeps its merged pull requests.
fn open_below(stack: &Value, number: u64) -> Option<Vec<u64>> {
    let entries = stack["pull_requests"].as_array()?;
    let position = entries
        .iter()
        .position(|pr| pr["number"].as_u64() == Some(number))?;
    Some(
        entries[..position]
            .iter()
            .filter(|pr| pr["state"].as_str() == Some("open"))
            .filter_map(|pr| pr["number"].as_u64())
            .collect(),
    )
}

impl GitHubCli {
    /// `gh api`, returning GitHub's JSON even for a refusal: `gh` prints the
    /// body of a failed request too.
    pub(super) async fn stack_api(
        &self,
        args: Vec<String>,
        body: Option<&Value>,
        timeout: Duration,
    ) -> Result<(bool, Value), ChangeRequestError> {
        let output = self
            .runner
            .run(ProcessRequest {
                args: std::iter::once("api".to_owned()).chain(args).collect(),
                stdin: body.map(|body| body.to_string().into_bytes()),
                timeout,
                ..github_request()
            })
            .await
            .map_err(classify_run_error)?;
        if !output.success {
            match classify_github_failure(&output.stderr) {
                ChangeRequestError::CommandFailed => {}
                error => return Err(error),
            }
        }
        match serde_json::from_slice(&output.stdout) {
            Ok(value) => Ok((output.success, value)),
            Err(_) if output.success => Err(ChangeRequestError::Decode),
            Err(_) => Err(ChangeRequestError::CommandFailed),
        }
    }

    /// Merge a stacked pull request; `Ok(Some(reason))` when it didn't merge.
    pub(super) async fn merge_stacked(
        &self,
        url: &str,
        method: zuse_protocol::ChangeRequestMergeMethod,
        head: Option<&str>,
    ) -> Result<Option<String>, ChangeRequestError> {
        use zuse_protocol::ChangeRequestMergeMethod as Method;
        let parsed = reqwest::Url::parse(url).map_err(|_| ChangeRequestError::Decode)?;
        let parts: Vec<_> = parsed.path().trim_matches('/').split('/').collect();
        let repository = format!("repos/{}/{}", parts[0], parts[1]);
        let number: u64 = parts[3].parse().map_err(|_| ChangeRequestError::Decode)?;
        let pull = format!("{repository}/pulls/{number}");

        let (ok, detail) = self
            .stack_api(vec![pull.clone()], None, POLL_TIMEOUT)
            .await?;
        if !ok {
            return Ok(Some(reason(&detail)));
        }
        let stack = detail["stack"]["number"]
            .as_u64()
            .ok_or(ChangeRequestError::Decode)?;
        let (ok, stack) = self
            .stack_api(
                vec![format!("{repository}/stacks/{stack}")],
                None,
                POLL_TIMEOUT,
            )
            .await?;
        if !ok {
            return Ok(Some(reason(&stack)));
        }
        let below = open_below(&stack, number).ok_or(ChangeRequestError::Decode)?;
        if !below.is_empty() {
            let below = below
                .iter()
                .map(|number| format!("#{number}"))
                .collect::<Vec<_>>()
                .join(", ");
            return Ok(Some(format!(
                "Merging this would also merge the open pull requests below it in the stack: \
                 {below}. Merge those first, starting from the bottom."
            )));
        }

        // Pin a head either way, so a push while GitHub works cancels it.
        let sha = head
            .or_else(|| detail["head"]["sha"].as_str())
            .ok_or(ChangeRequestError::Decode)?;
        let body = serde_json::json!({
            "sha": sha,
            "merge_method": match method {
                Method::Squash => "squash",
                Method::Merge => "merge",
                Method::Rebase => "rebase",
            },
        });
        let endpoint = format!("{pull}/merge-async");
        let (_, mut result) = self
            .stack_api(
                vec![
                    "--method".into(),
                    "PUT".into(),
                    endpoint.clone(),
                    "--input".into(),
                    "-".into(),
                ],
                Some(&body),
                POLL_TIMEOUT * 2,
            )
            .await?;
        // A merge already under way is refused with its own pending result,
        // so it is followed like one started here.
        let uuid = result["details"]["uuid"].as_str().map(str::to_owned);
        let deadline = tokio::time::Instant::now() + MERGE_WAIT;
        loop {
            match result["status"].as_str() {
                Some("merged" | "enqueued") => return Ok(None),
                Some("pending") => {}
                _ => return Ok(Some(reason(&result))),
            }
            let uuid = uuid
                .as_deref()
                .filter(|uuid| uuid.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
                .ok_or(ChangeRequestError::Decode)?;
            tokio::time::sleep(POLL_INTERVAL).await;
            if tokio::time::Instant::now() >= deadline {
                return Ok(Some(STILL_MERGING.into()));
            }
            // GitHub has the merge; a failed look at it doesn't undo that.
            if let Ok((true, next)) = self
                .stack_api(vec![format!("{endpoint}/{uuid}")], None, POLL_TIMEOUT)
                .await
            {
                result = next;
            }
        }
    }
}

/// GitHub's reason in a failed merge result or an API error body.
fn reason(value: &Value) -> String {
    let message = value["details"]["message"]
        .as_str()
        .or_else(|| value["message"].as_str())
        .unwrap_or_default();
    github_refusal(message.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::super::tests::{FakeProcessRunner, command_success};
    use super::*;
    use serde_json::json;
    use zuse_protocol::{ChangeRequestMergeMethod as Method, ChangeRequestUpdate as Update};

    const URL: &str = "https://github.com/acme/app/pull/2";
    const REFUSED: &str = "GraphQL: This pull request is part of a stack and must be merged using \
        the asynchronous merge REST API. For more information, see \
        https://docs.github.com/rest/pulls/pulls#merge-a-pull-request-asynchronously \
        (mergePullRequest)";

    type Response = Result<ProcessOutput, ProcessRunError>;

    fn ok(value: Value) -> Response {
        command_success(value.to_string())
    }

    fn failed(stdout: String, stderr: &str) -> Response {
        Ok(ProcessOutput {
            success: false,
            stdout: stdout.into_bytes(),
            stderr: stderr.as_bytes().to_vec(),
            stdout_truncated: false,
        })
    }

    /// The refused merge, then the two reads that place #2 in its stack.
    fn stacked(below: &str) -> Vec<Response> {
        vec![
            failed(String::new(), REFUSED),
            ok(json!({ "head": { "sha": "b".repeat(40) }, "stack": { "number": 9 } })),
            ok(json!({ "pull_requests": [
                { "number": 1, "state": below },
                { "number": 2, "state": "open" },
                { "number": 3, "state": "open" },
            ] })),
        ]
    }

    async fn merge(
        responses: Vec<Response>,
    ) -> (
        Result<Option<String>, ChangeRequestError>,
        Vec<ProcessRequest>,
    ) {
        let runner = FakeProcessRunner::with_responses(responses);
        let result = GitHubCli::with_runner(runner.clone())
            .update_pull_request_at_head(
                URL,
                Update::Merge {
                    method: Method::Squash,
                },
                Some(&"a".repeat(40)),
            )
            .await;
        (result, runner.requests())
    }

    #[tokio::test(start_paused = true)]
    async fn stacked_merge_goes_async_and_waits_for_the_result() {
        let pending = json!({ "status": "pending", "details": { "message": "", "uuid": "ab-1" } });
        let mut responses = stacked("closed");
        responses.extend([
            ok(pending.clone()),
            ok(pending),
            Err(ProcessRunError::Timeout),
            ok(json!({ "status": "merged", "details": { "message": "", "sha": "c" } })),
        ]);
        let (result, requests) = merge(responses).await;
        assert_eq!(result.unwrap(), None);
        assert_eq!(
            requests[3].args,
            [
                "api",
                "--method",
                "PUT",
                "repos/acme/app/pulls/2/merge-async",
                "--input",
                "-"
            ]
        );
        let body: Value = serde_json::from_slice(requests[3].stdin.as_ref().unwrap()).unwrap();
        assert_eq!(
            body,
            json!({ "sha": "a".repeat(40), "merge_method": "squash" })
        );
        assert_eq!(
            requests[4].args,
            ["api", "repos/acme/app/pulls/2/merge-async/ab-1"]
        );
        assert_eq!(requests.len(), 7);
    }

    #[tokio::test(start_paused = true)]
    async fn open_pull_requests_below_are_never_merged_unasked() {
        let (result, requests) = merge(stacked("open")).await;
        let reason = result.unwrap().unwrap();
        assert!(reason.contains("#1.") && !reason.contains("#3"), "{reason}");
        assert_eq!(requests.len(), 3, "nothing was written");
    }

    #[tokio::test(start_paused = true)]
    async fn github_reasons_for_refusing_a_stacked_merge_are_kept() {
        for body in [
            json!({ "status": "failed", "details": { "message": "Pull request is a draft." } }),
            json!({ "message": "Pull request is a draft.", "status": "422" }),
        ] {
            let mut responses = stacked("closed");
            responses.push(failed(body.to_string(), "gh: HTTP 400"));
            let (result, _) = merge(responses).await;
            assert_eq!(result.unwrap().as_deref(), Some("Pull request is a draft."));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_stacked_merge_is_reported_as_still_running() {
        let mut responses = stacked("closed");
        responses.extend((0..20).map(|_| {
            ok(json!({ "status": "pending", "details": { "message": "", "uuid": "ab-1" } }))
        }));
        let (result, _) = merge(responses).await;
        assert_eq!(result.unwrap().as_deref(), Some(STILL_MERGING));
    }

    #[test]
    fn only_a_refused_merge_goes_async() {
        assert!(needs_stack_merge(REFUSED.as_bytes()));
        assert!(!needs_stack_merge(
            REFUSED
                .replace("mergePullRequest", "enablePullRequestAutoMerge")
                .as_bytes()
        ));
        assert!(!needs_stack_merge(
            b"GraphQL: Merge conflict (mergePullRequest)"
        ));
    }
}
