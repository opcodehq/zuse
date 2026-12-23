//! Host-independent PR reads. Only these three read shapes are accepted; neither
//! an API path nor a GraphQL document ever comes from the client.
use super::*;
use zuse_protocol::{
    ChangeRequestDetail, ChangeRequestFilter, ChangeRequestListItem, ChangeRequestPage,
    change_request_assessment::{ChangeRequestCi, CiState, valid_head_oid},
    pull_request_links::{parse_url, valid_repository},
};

// The engine's cache flags are accepted for wire compatibility. This route always reads GitHub.
#[derive(Deserialize)]
#[serde(
    tag = "method",
    content = "payload",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum PullRequestRead {
    #[serde(rename = "ListChangeRequestPage")]
    List {
        repository: String,
        filter: ChangeRequestFilter,
        after: Option<String>,
        #[serde(rename = "cached")]
        _cached: Option<bool>,
        #[serde(rename = "refresh")]
        _refresh: Option<bool>,
    },
    #[serde(rename = "GetChangeRequest")]
    Detail {
        url: String,
        #[serde(rename = "refresh")]
        _refresh: Option<bool>,
    },
    #[serde(rename = "GetChangeRequestDiff")]
    Diff {
        url: String,
        head_ref_oid: String,
        base_ref_oid: String,
        #[serde(rename = "refresh")]
        _refresh: Option<bool>,
    },
}

fn invalid() -> ApiError {
    ApiError::bad_request("invalid_github_pull_request_read")
}

fn target(url: &str) -> Result<(String, u64), ApiError> {
    parse_url(url)
        .filter(|(repo, n)| {
            *n <= i32::MAX as u64 && url == format!("https://github.com/{repo}/pull/{n}")
        })
        .ok_or_else(invalid)
}

impl NativeGithub {
    pub(crate) async fn read_pull_request(
        &self,
        access: &Access,
        request: PullRequestRead,
    ) -> Result<Value, ApiError> {
        self.require(access)?;
        let (repo, query, variables) = match request {
            PullRequestRead::List {
                repository,
                filter,
                after,
                ..
            } => {
                if !valid_repository(&repository)
                    || after
                        .as_ref()
                        .is_some_and(|c| c.is_empty() || c.len() > 1024)
                {
                    return Err(invalid());
                }
                let qualifier = match filter {
                    ChangeRequestFilter::All => "is:open",
                    ChangeRequestFilter::Authored => "is:open author:@me",
                    ChangeRequestFilter::Reviewing => "is:open review-requested:@me",
                    ChangeRequestFilter::Merged => "is:merged",
                    ChangeRequestFilter::AllStates => "",
                };
                let search = format!("is:pr repo:{repository} {qualifier} sort:updated-desc");
                (repository, LIST, json!({"search": search, "after": after}))
            }
            PullRequestRead::Detail { url, .. } => {
                let (repo, number) = target(&url)?;
                (repo, DETAIL, json!({"number":number}))
            }
            PullRequestRead::Diff {
                url,
                head_ref_oid,
                base_ref_oid,
                ..
            } => {
                let (repo, number) = target(&url)?;
                if !valid_head_oid(&head_ref_oid) || !valid_head_oid(&base_ref_oid) {
                    return Err(invalid());
                }
                let grant = self
                    .scoped_git(&access.owner_id, &access.actor.account_id, &repo)
                    .await?;
                let token = grant.token.as_str();
                let pr = self
                    .get(&format!("/repos/{repo}/pulls/{number}"), token)
                    .await?;
                let path = compare_path(&repo, &pr, &base_ref_oid, &head_ref_oid)?;
                return self.read_diff(&path, token).await;
            }
        };
        let grant = self
            .scoped_git(&access.owner_id, &access.actor.account_id, &repo)
            .await?;
        let (owner, name) = repo.split_once('/').ok_or_else(invalid)?;
        let mut variables = variables;
        variables["owner"] = json!(owner);
        variables["name"] = json!(name);
        let (status, mut value) = self
            .response(
                self.http
                    .post(self.api("/graphql"))
                    .bearer_auth(grant.token.as_str())
                    .json(&json!({"query":query,"variables":variables})),
            )
            .await?;
        match status {
            200 => {}
            401 => return Err(reconnect()),
            403 | 404 => return Err(ApiError::forbidden("github_repository_access_denied")),
            _ => return Err(unavailable()),
        }
        if value["errors"]
            .as_array()
            .is_some_and(|errors| !errors.is_empty())
        {
            return Err(unavailable());
        }
        let mut data = value["data"].take();
        if !data["repository"]["nameWithOwner"]
            .as_str()
            .is_some_and(|name| name.eq_ignore_ascii_case(&repo))
        {
            return Err(ApiError::forbidden("github_repository_access_denied"));
        }
        if let Some(number) = variables["number"].as_u64() {
            let detail = detail(data, &repo, number)?;
            serde_json::to_value(detail).map_err(|_| unavailable())
        } else {
            let page = page(data["search"].take(), &repo)?;
            serde_json::to_value(page).map_err(|_| unavailable())
        }
    }

    async fn read_diff(&self, path: &str, token: &str) -> Result<Value, ApiError> {
        let mut response = self
            .http
            .get(self.api(path))
            .bearer_auth(token)
            .header("Accept", "application/vnd.github.diff")
            .header("User-Agent", "Zuse-GitHub-Authority")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .send()
            .await
            .map_err(|_| unavailable())?;
        if response.status() != 200 {
            return Err(unavailable());
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| unavailable())? {
            if bytes.len() + chunk.len() > 8 * 1024 * 1024 {
                return Err(ApiError::bad_request("github_diff_too_large"));
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(Value::String(String::from_utf8_lossy(&bytes).into_owned()))
    }
}

// Check that the requested pair belongs to this PR, then compare immutable SHAs,
// not a mutable PR ref that can move between the two reads.
fn compare_path(repo: &str, pr: &Value, base: &str, head: &str) -> Result<String, ApiError> {
    if pr["base"]["sha"] != base || pr["head"]["sha"] != head {
        return Err(ApiError::conflict("github_pull_request_revision_changed"));
    }
    Ok(format!("/repos/{repo}/compare/{base}...{head}"))
}

const LIST: &str = r#"
query($owner:String!, $name:String!, $search:String!, $after:String) {
  repository(owner:$owner,name:$name) { nameWithOwner }
  search(query:$search,type:ISSUE,first:50,after:$after) {
    issueCount pageInfo { hasNextPage endCursor }
    nodes { ... on PullRequest {
      repository { nameWithOwner } author { login avatarUrl(size:64) }
      number title url state isDraft mergeable reviewDecision createdAt updatedAt additions deletions
      headRefOid viewerDidAuthor viewerLatestReviewRequest { id }
      reviewRequests(first:100) { nodes { id } pageInfo { hasNextPage } }
      statusCheckRollup { commit { oid } state contexts { totalCount } }
    } }
  }
}"#;

const DETAIL: &str = r#"
query($owner:String!, $name:String!, $number:Int!) {
  viewer { login }
  repository(owner:$owner,name:$name) {
    nameWithOwner
    pullRequest(number:$number) {
      number title body url state isDraft mergeable reviewDecision additions deletions
      headRefName headRefOid baseRefName baseRefOid headRepository { nameWithOwner }
      autoMergeRequest { mergeMethod } author { login avatarUrl(size:64) }
      viewerDidAuthor viewerLatestReviewRequest { id }
      reviewRequests(first:100) { nodes { id } pageInfo { hasNextPage } }
      comments(last:100) { nodes { id url author { login avatarUrl(size:64) } viewerDidAuthor body createdAt } }
      reviews(last:100) { nodes { id url author { login avatarUrl(size:64) } viewerDidAuthor body state createdAt submittedAt } }
      reviewThreads(last:100) { nodes {
        id path isResolved isOutdated line startLine originalLine originalStartLine diffSide startDiffSide
        comments(first:100) { nodes {
          id url author { login avatarUrl(size:64) } viewerDidAuthor body createdAt diffHunk replyTo { id }
        } }
      } }
      files(first:100) { nodes { path additions deletions } }
      commits(last:100) { nodes { commit {
        oid messageHeadline authoredDate committedDate additions deletions authors(first:10) { nodes { name user { login } } }
      } } }
      statusCheckRollup { commit { oid } state contexts(first:100) { totalCount nodes {
        ... on CheckRun { name status conclusion detailsUrl databaseId startedAt completedAt }
        ... on StatusContext { context state targetUrl }
      } } }
    }
  }
}"#;

// GraphQL returns explicit nulls (e.g. a deleted author); protocol defaults are
// applied to absent keys. The typed decode also drops provider-only fields.
fn normalize(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.retain(|_, v| !v.is_null());
            map.values_mut().for_each(normalize);
        }
        Value::Array(items) => {
            items.retain(|v| !v.is_null());
            items.iter_mut().for_each(normalize);
        }
        _ => {}
    }
}

fn common(pr: &mut Value) -> Result<(), ApiError> {
    let head = pr["headRefOid"]
        .as_str()
        .filter(|oid| valid_head_oid(oid))
        .ok_or_else(unavailable)?;
    let rollup = &pr["statusCheckRollup"];
    let mut ci = ChangeRequestCi::default();
    if rollup["commit"]["oid"] == head {
        ci.total_count = rollup["contexts"]["totalCount"]
            .as_u64()
            .unwrap_or_default();
        ci.state = match rollup["state"].as_str() {
            Some("SUCCESS") if ci.total_count > 0 => CiState::Passed,
            Some("PENDING" | "EXPECTED") => CiState::Pending,
            Some("FAILURE" | "ERROR") => CiState::Failed,
            _ => CiState::Unknown,
        };
        pr["statusCheckRollup"] = pr["statusCheckRollup"]["contexts"]["nodes"].take();
    } else {
        pr["statusCheckRollup"] = Value::Null;
    }
    pr["ci"] = json!(ci);
    let requested = &pr["viewerLatestReviewRequest"]["id"];
    let found = !requested.is_null()
        && pr["reviewRequests"]["nodes"]
            .as_array()
            .is_some_and(|nodes| nodes.iter().any(|node| node["id"] == *requested));
    if found || pr["reviewRequests"]["pageInfo"]["hasNextPage"] == false {
        pr["viewerReviewRequested"] = json!(found);
    }
    Ok(())
}

fn page(mut search: Value, repo: &str) -> Result<ChangeRequestPage, ApiError> {
    let mut items: Vec<ChangeRequestListItem> = Vec::new();
    for pr in search["nodes"]
        .as_array_mut()
        .ok_or_else(unavailable)?
        .iter_mut()
        .filter(|pr| !pr.is_null())
    {
        if !pr["repository"]["nameWithOwner"]
            .as_str()
            .is_some_and(|name| name.eq_ignore_ascii_case(repo))
        {
            return Err(unavailable());
        }
        common(pr)?;
        pr["provider"] = json!("github");
        pr["repository"] = json!(repo);
        pr["state"] = json!(
            pr["state"]
                .as_str()
                .ok_or_else(unavailable)?
                .to_ascii_lowercase()
        );
        pr["mergeability"] = json!(
            pr["mergeable"]
                .as_str()
                .unwrap_or("UNKNOWN")
                .to_ascii_lowercase()
        );
        pr["reviewDecision"] = json!(match pr["reviewDecision"].as_str() {
            Some("APPROVED") => "approved",
            Some("CHANGES_REQUESTED") => "changesRequested",
            Some("REVIEW_REQUIRED") => "reviewRequired",
            _ => "unknown",
        });
        normalize(pr);
        items.push(serde_json::from_value(pr.take()).map_err(|_| unavailable())?);
    }
    let info = &search["pageInfo"];
    Ok(ChangeRequestPage {
        items,
        next_cursor: info["endCursor"]
            .as_str()
            .filter(|_| info["hasNextPage"] == true)
            .map(str::to_owned),
        total_count: search["issueCount"].as_u64(),
        fetched_at: Some(chrono::Utc::now()),
        host: None,
    })
}

fn detail(mut data: Value, repo: &str, number: u64) -> Result<ChangeRequestDetail, ApiError> {
    let mut pr = data["repository"]["pullRequest"].take();
    if pr["number"] != number
        || !pr["url"]
            .as_str()
            .and_then(parse_url)
            .is_some_and(|(name, n)| name.eq_ignore_ascii_case(repo) && n == number)
    {
        return Err(ApiError::not_found("github_pull_request_not_found"));
    }
    common(&mut pr)?;
    pr["viewerLogin"] = data["viewer"]["login"].take();
    for key in ["comments", "reviews", "reviewThreads", "files", "commits"] {
        pr[key] = pr[key]["nodes"].take();
    }
    if let Some(threads) = pr["reviewThreads"].as_array_mut() {
        for thread in threads.iter_mut().filter(|t| !t.is_null()) {
            thread["comments"] = thread["comments"]["nodes"].take();
        }
    }
    if let Some(commits) = pr["commits"].as_array_mut() {
        for node in commits.iter_mut().filter(|c| !c.is_null()) {
            *node = node["commit"].take();
            node["authors"] = node["authors"]["nodes"].take();
            if let Some(authors) = node["authors"].as_array_mut() {
                for author in authors.iter_mut().filter(|a| !a.is_null()) {
                    author["login"] = author["user"]["login"].take();
                }
            }
        }
    }
    normalize(&mut pr);
    serde_json::from_value(pr).map_err(|_| unavailable())
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPO: &str = "acme/mobile";
    const URL: &str = "https://github.com/acme/mobile/pull/12";

    #[test]
    fn only_the_three_mobile_read_payloads_are_allowed() {
        let parse = |method, payload| {
            serde_json::from_value::<PullRequestRead>(json!({"method":method,"payload":payload}))
        };
        for filter in ["all", "authored", "reviewing", "merged", "allStates"] {
            assert!(parse("ListChangeRequestPage", json!({"repository":REPO,"filter":filter,"cached":true,"refresh":false,"after":"cursor"})).is_ok());
        }
        assert!(parse("GetChangeRequest", json!({"url":URL,"refresh":false})).is_ok());
        assert!(parse("GetChangeRequestDiff", json!({"url":URL,"refresh":false,"baseRefOid":"b".repeat(40),"headRefOid":"a".repeat(40)})).is_ok());
        assert!(parse("GetChangeRequestDiff", json!({"url":URL})).is_err());
        assert!(parse("GetChangeRequest", json!({"url":URL,"query":"other"})).is_err());
        assert!(parse("PostChangeRequestComment", json!({"url":URL,"body":"test"})).is_err());
        assert!(parse("GetChangeRequestRepository", json!({"cwd":"path"})).is_err());
        assert_eq!(target(URL).unwrap(), (REPO.into(), 12));
        for url in [
            "https://example.com/a/b/pull/1",
            "https://github.com/../b/pull/1",
            "https://github.com/a/b/pull/1/files",
        ] {
            assert!(target(url).is_err());
        }
    }

    #[test]
    fn compares_only_the_two_requested_revisions_of_the_pr() {
        let base = "b".repeat(40);
        let head = "a".repeat(40);
        let pr = json!({"head":{"sha":head},"base":{"sha":base}});
        assert_eq!(
            compare_path(REPO, &pr, &base, &head).unwrap(),
            format!("/repos/{REPO}/compare/{base}...{head}")
        );
        assert!(compare_path(REPO, &pr, &base, &base).is_err());
        assert!(compare_path(REPO, &pr, &head, &head).is_err());
    }

    fn pull() -> Value {
        json!({
            "title":"Read PRs", "url":URL, "number":12, "repository":{"nameWithOwner":REPO},
            "createdAt":"2026-01-02T03:04:05Z", "updatedAt":"2026-01-02T03:04:06Z",
            "headRefOid":"a".repeat(40), "baseRefOid":"b".repeat(40), "author":null,
            "state":"OPEN", "isDraft":false, "mergeable":"MERGEABLE", "reviewDecision":"CHANGES_REQUESTED",
            "viewerLatestReviewRequest":{"id":"1"},"reviewRequests":{"nodes":[{"id":"1"}]},
            "statusCheckRollup":{"commit":{"oid":"a".repeat(40)},"state":"SUCCESS","contexts":{"totalCount":1,"nodes":[{"name":"build", "conclusion":"SUCCESS", "completedAt":null}]}},
            "additions":5, "deletions":4
        })
    }

    #[test]
    fn page_preserves_cursor_and_viewer_state_and_never_crosses_repositories() {
        let search = json!({"issueCount":51,"nodes":[null,pull()],"pageInfo":{"hasNextPage":true,"endCursor":"next"}});
        assert!(page(search.clone(), "acme/other").is_err());
        let result = serde_json::to_value(page(search, REPO).unwrap()).unwrap();
        assert_eq!(result["nextCursor"], "next");
        assert_eq!(result["totalCount"], 51);
        let row = &result["items"][0];
        assert_eq!(row["viewerReviewRequested"], true);
        assert_eq!(row["ci"]["state"], "passed");
        assert_eq!(row["reviewDecision"], "changesRequested");
        assert_eq!(row["state"], "open");
        assert_eq!(row["mergeability"], "mergeable");
    }

    #[test]
    fn detail_flattens_connections_and_excludes_stale_checks() {
        let mut pr = pull();
        pr["reviewThreads"] =
            json!({"nodes":[{"comments":{"nodes":[{"body":"inline","author":null}]}}]});
        pr["commits"] =
            json!({"nodes":[{"commit":{"authors":{"nodes":[{"user":{"login":"viewer"}}]}}}]});
        let mut data = json!({"repository":{"pullRequest":pr},"viewer":{"login":"viewer"}});
        let result = detail(data.clone(), REPO, 12).unwrap();
        assert_eq!(result.viewer_login.as_deref(), Some("viewer"));
        assert_eq!(result.review_threads.unwrap()[0].comments[0].body, "inline");
        assert_eq!(
            result.commits.unwrap()[0].authors[0].login.as_deref(),
            Some("viewer")
        );
        assert_eq!(result.status_check_rollup[0].name, "build");
        data["repository"]["pullRequest"]["headRefOid"] = json!("c".repeat(40));
        let stale = detail(data, REPO, 12).unwrap();
        assert_eq!(stale.ci.state, CiState::Unknown);
        assert!(stale.status_check_rollup.is_empty());
    }
}
