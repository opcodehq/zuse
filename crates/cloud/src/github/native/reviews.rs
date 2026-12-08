//! Zuse Review results posted as the Zuse GitHub App.
//!
//! The review itself runs on the user's device with their own model subscription; the
//! device sends the verified review here. Authority comes from the initiating user: their
//! scoped grant must reach the repository and they must be able to push to it. Identity
//! comes from the App: the review and its check run are written with an installation token
//! narrowed to that one repository, so they appear as Zuse rather than as the user.
use super::*;

pub use zuse_protocol::code_review::plan::ReviewPlan;

/// Review pages searched for an earlier post of the same review.
const REVIEW_PAGES: u32 = 10;
const CHECK_NAME: &str = "Zuse Review";

/// Only Zuse Review shapes (the plan contract's invariants), so the App can't be used to post
/// arbitrary approvals or text. Returns the repository's name.
fn accepted(plan: &ReviewPlan) -> Result<&str, ApiError> {
    plan.validate()
        .map(|(_, name)| name)
        .map_err(|_| ApiError::bad_request("invalid_code_review"))
}

/// GitHub's "create a review" request: the plan's review, reposted as is.
fn review_request(plan: &ReviewPlan) -> Value {
    json!({
        "commit_id": plan.head,
        "event": "COMMENT",
        "body": plan.review.body,
        "comments": plan.review.comments,
    })
}

fn github_url(value: &Value) -> Option<String> {
    value
        .as_str()
        .and_then(zuse_protocol::github::https_url)
        .map(String::from)
}

impl NativeGithub {
    /// Posts a verified Zuse Review as the App and records a `Zuse Review` check run on the
    /// reviewed commit. Posting the same review twice returns the first post.
    pub async fn post_code_review(
        &self,
        access: &Access,
        plan: &ReviewPlan,
    ) -> Result<Value, ApiError> {
        self.require(access)?;
        let name = accepted(plan)?;
        let repository = plan.repository.as_str();
        let grant = self
            .scoped_git(&access.owner_id, &access.actor.account_id, repository)
            .await?;
        // Reviews speak for the repository, so only people who can push may request one.
        let repo = self
            .get(&format!("/repos/{repository}"), grant.token.as_str())
            .await?;
        if repo["permissions"]["push"] != true {
            return Err(ApiError::forbidden("github_repository_write_required"));
        }
        let (token, checks) = self.review_token(grant.installation_id, name).await?;
        drop(grant);
        let pull = self
            .get(
                &format!("/repos/{repository}/pulls/{}", plan.number),
                token.as_str(),
            )
            .await?;
        if pull["state"] != "open" {
            return Err(ApiError::conflict("github_pull_request_closed"));
        }
        if pull["head"]["sha"] != plan.head.as_str() {
            return Err(ApiError::conflict("github_pull_request_moved"));
        }
        let marker = plan.marker();
        for page in 1..=REVIEW_PAGES {
            let reviews = self
                .get(
                    &format!(
                        "/repos/{repository}/pulls/{}/reviews?per_page=100&page={page}",
                        plan.number
                    ),
                    token.as_str(),
                )
                .await?;
            let reviews = reviews.as_array().ok_or_else(unavailable)?;
            if let Some(url) = reviews
                .iter()
                .find(|r| {
                    r["user"]["type"] == "Bot"
                        && r["body"].as_str().is_some_and(|b| b.contains(&marker))
                })
                .and_then(|r| github_url(&r["html_url"]))
            {
                return Ok(json!({"url":url,"check":false,"existing":true}));
            }
            if reviews.len() < 100 {
                break;
            }
        }
        let (status, posted) = self
            .response(
                self.http
                    .post(self.api(&format!(
                        "/repos/{repository}/pulls/{}/reviews",
                        plan.number
                    )))
                    .bearer_auth(token.as_str())
                    .json(&review_request(plan)),
            )
            .await?;
        match status {
            200 | 201 => {}
            // A comment outside the diff, or a push between the check above and the post.
            422 => return Err(ApiError::conflict("github_review_rejected")),
            403 | 404 => return Err(ApiError::forbidden("github_repository_access_denied")),
            _ => return Err(unavailable()),
        }
        let url = github_url(&posted["html_url"]).ok_or_else(unavailable)?;
        let check = checks && self.check_run(repository, plan, &url, token.as_str()).await;
        Ok(json!({"url":url,"check":check,"existing":false}))
    }

    /// An installation token for one repository. Check runs need the App's Checks
    /// permission; installations that haven't granted it still get the review.
    async fn review_token(
        &self,
        installation: i64,
        name: &str,
    ) -> Result<(Zeroizing<String>, bool), ApiError> {
        let attempts = [
            (json!({"pull_requests":"write","checks":"write"}), true),
            (json!({"pull_requests":"write"}), false),
        ];
        for (permissions, checks) in attempts {
            let (status, value) = self
                .response(
                    self.http
                        .post(self.api(&format!("/app/installations/{installation}/access_tokens")))
                        .bearer_auth(self.app_token()?)
                        .json(&json!({"repositories":[name],"permissions":permissions})),
                )
                .await?;
            match status {
                201 => {
                    let token = value["token"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or_else(unavailable)?;
                    return Ok((Zeroizing::new(token.to_owned()), checks));
                }
                // The installation hasn't granted the requested permission.
                422 if checks => continue,
                403 | 404 | 422 => {
                    return Err(ApiError::forbidden("github_review_permission_missing"));
                }
                _ => return Err(unavailable()),
            }
        }
        Err(unavailable())
    }

    /// Best effort: the review is already posted, so a failed check run doesn't fail it.
    async fn check_run(&self, repository: &str, plan: &ReviewPlan, url: &str, token: &str) -> bool {
        let conclusion = if plan.check.findings == 0 {
            "success"
        } else {
            "neutral"
        };
        let result = self
            .response(
                self.http
                    .post(self.api(&format!("/repos/{repository}/check-runs")))
                    .bearer_auth(token)
                    .json(&json!({
                        "name": CHECK_NAME,
                        "head_sha": plan.head,
                        "status": "completed",
                        "conclusion": conclusion,
                        "details_url": url,
                        "external_id": plan.key,
                        "output": {"title": plan.check.title, "summary": plan.check.summary},
                    })),
            )
            .await;
        matches!(result, Ok((201, _)))
    }
}

#[cfg(test)]
mod tests {
    // The plan's invariants are tested with the contract in `zuse_protocol::code_review::plan`.
    use super::*;

    fn fixture() -> Value {
        serde_json::from_str(include_str!(
            "../../../../protocol/tests/fixtures/review-plan-v1.json"
        ))
        .unwrap()
    }

    #[test]
    fn a_runner_plan_is_reposted_as_is_and_others_are_refused() {
        let plan: ReviewPlan = serde_json::from_value(fixture()).unwrap();
        assert_eq!(accepted(&plan).unwrap(), "storefront");
        assert_eq!(review_request(&plan), fixture()["review"]);
        let mut moved = plan.clone();
        moved.review.commit_id = "b".repeat(40);
        let error = accepted(&moved).unwrap_err();
        assert_eq!(
            (error.status.as_u16(), error.code),
            (400, "invalid_code_review")
        );
    }
}
