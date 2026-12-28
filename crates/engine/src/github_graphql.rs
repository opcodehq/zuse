//! Split, low-cost, and aliased-batched GitHub GraphQL queries + smart PR sync decay.
//!
//! Replaces the old two-subprocess (`gh pr view` + monolithic `GITHUB_PR_METADATA_QUERY`)
//! flow with:
//! 1. `PR_DETAIL_QUERY` — one direct GraphQL read for a single PR's detail/checks.
//! 2. `REPO_METADATA_QUERY` — repository-wide `assignableUsers` + open PR stack list,
//!    fetched separately and cached per-repository for 5 minutes.
//! 3. `batch_watch_fingerprints` — aliased GraphQL batching (up to 25 PRs per HTTP
//!    request) to detect changes cheaply before running a full PR read.

use std::collections::HashMap;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use zuse_protocol::change_request_assessment::{ChangeRequestCi, CiState, valid_head_oid};
use zuse_protocol::{
    ChangeRequestActor, ChangeRequestAutoMerge, ChangeRequestCheck, ChangeRequestComment,
    ChangeRequestCommit, ChangeRequestCommitAuthor, ChangeRequestDetail, ChangeRequestFile,
    ChangeRequestHeadRepository, ChangeRequestPerson, ChangeRequestStackEntry,
};

use crate::github_http::GitHubHttpClient;
use crate::source_control::ChangeRequestError;

/// Maximum PRs packed into one aliased GraphQL batch request (matches T3 Code's 25-item sweet spot).
pub const MAX_BATCH_SIZE: usize = 25;

/// Open PRs untouched for this long drop to the quiet polling cadence.
pub const QUIET_AFTER: Duration = Duration::from_secs(30 * 60);
/// Cadence for quiet (untouched > 30m) open PRs.
pub const QUIET_POLL_INTERVAL: Duration = Duration::from_secs(5 * 60);
/// Active open PR cadence when CI is not pending.
pub const ACTIVE_POLL_INTERVAL: Duration = Duration::from_secs(60);
/// Fast cadence while CI checks are actively pending.
pub const PENDING_CI_POLL_INTERVAL: Duration = Duration::from_secs(15);
/// Closed PRs older than this stop background polling (merged PRs stop immediately).
pub const CLOSED_FINAL_AFTER: Duration = Duration::from_secs(24 * 60 * 60);
/// How long repository-level metadata (assignableUsers, open PRs for stack detection) is cached.
pub const REPO_METADATA_TTL: Duration = Duration::from_secs(5 * 60);

/// Single-PR detail query replacing both `gh pr view --json ...` and the PR portion
/// of the old monolithic `GITHUB_PR_METADATA_QUERY`.
pub const PR_DETAIL_QUERY: &str = r#"
query($owner: String!, $name: String!, $number: Int!) {
  viewer { login }
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      number
      title
      body
      url
      state
      isDraft
      reviewDecision
      mergeable
      additions
      deletions
      updatedAt
      closedAt
      mergedAt
      baseRefName
      baseRefOid
      headRefName
      headRefOid
      viewerDidAuthor
      viewerLatestReviewRequest { id }
      author { login avatarUrl(size: 64) }
      headRepository { nameWithOwner }
      autoMergeRequest { mergeMethod }
      reviewRequests(first: 100) { nodes { id } pageInfo { hasNextPage } }
      files(first: 100) {
        nodes { path additions deletions }
      }
      comments(first: 100) {
        nodes {
          id
          url
          viewerDidAuthor
          body
          createdAt
          authorAssociation
          author { __typename login avatarUrl(size: 64) }
        }
      }
      reviews(first: 100) {
        nodes {
          id
          url
          viewerDidAuthor
          body
          state
          createdAt
          submittedAt
          authorAssociation
          author { __typename login avatarUrl(size: 64) }
        }
      }
      commits(first: 100) {
        nodes {
          commit {
            oid
            messageHeadline
            authoredDate
            committedDate
            additions
            deletions
            authors(first: 5) {
              nodes { name user { login } }
            }
          }
        }
      }
      statusCheckRollup {
        commit { oid }
        state
        contexts(first: 100) {
          totalCount
          checkRunCountsByState { state count }
          statusContextCountsByState { state count }
          nodes {
            ... on CheckRun {
              name
              status
              conclusion
              detailsUrl
              databaseId
              startedAt
              completedAt
            }
            ... on StatusContext {
              context
              state
              targetUrl
            }
          }
        }
      }
    }
  }
}
"#;

/// Repository-wide metadata split out from per-PR reads so it is cached per repository
/// for 5 minutes instead of re-fetched on every PR view/poll.
pub const REPO_METADATA_QUERY: &str = r#"
query($owner: String!, $name: String!) {
  viewer { login }
  repository(owner: $owner, name: $name) {
    defaultBranchRef { name }
    assignableUsers(first: 100) {
      nodes { login name avatarUrl(size: 64) }
    }
    pullRequests(states: OPEN, first: 100, orderBy: { field: UPDATED_AT, direction: DESC }) {
      pageInfo { hasNextPage }
      nodes {
        number
        title
        url
        headRefName
        baseRefName
        isDraft
        isCrossRepository
      }
    }
  }
}
"#;

/// Lightweight fields for aliased multi-PR watch fingerprinting (1 HTTP request for up to 25 PRs).
const WATCH_FINGERPRINT_FIELDS: &str = r#"
  state
  mergeable
  headRefOid
  updatedAt
  closedAt
  mergedAt
  comments(first: 20, orderBy: { field: UPDATED_AT, direction: DESC }) {
    totalCount
    nodes { lastEditedAt }
  }
  reviews(last: 20) {
    totalCount
    nodes { lastEditedAt }
  }
  reviewThreads { totalCount }
  statusCheckRollup {
    state
    contexts {
      checkRunCountsByState { state count }
      statusContextCountsByState { state count }
    }
  }
"#;

#[derive(Debug, Clone, Default)]
pub struct RepoMetadata {
    pub viewer_login: Option<String>,
    pub default_branch: Option<String>,
    pub mentionable: Vec<ChangeRequestPerson>,
    pub open_prs: Vec<ChangeRequestStackEntry>,
    pub more_open: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrWatchTarget {
    pub owner: String,
    pub repo: String,
    pub number: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrWatchFingerprint {
    pub state: String,
    pub mergeable: String,
    pub head_ref_oid: String,
    pub updated_at: Option<DateTime<Utc>>,
    pub closed_at: Option<DateTime<Utc>>,
    pub merged_at: Option<DateTime<Utc>>,
    pub comment_count: u64,
    pub latest_comment_edit: Option<String>,
    pub review_count: u64,
    pub latest_review_edit: Option<String>,
    pub review_thread_count: u64,
    pub rollup_state: String,
    pub check_counts: Vec<(String, u64)>,
}

/// Compute the next background polling interval for a PR, implementing smart sync decay:
/// - `MERGED` -> `None` (stop background polling)
/// - `CLOSED` for > 24h -> `None` (stop background polling)
/// - `OPEN` with pending CI -> 15s
/// - `OPEN` untouched for > 30m -> 5m (quiet cadence)
/// - `OPEN` recently active -> 60s
pub fn next_poll_interval(
    state: &str,
    ci_state: CiState,
    updated_at: Option<DateTime<Utc>>,
    closed_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Option<Duration> {
    if state.eq_ignore_ascii_case("MERGED") {
        return None;
    }
    if state.eq_ignore_ascii_case("CLOSED") {
        if let Some(closed) = closed_at
            && now.signed_duration_since(closed)
                >= chrono::Duration::from_std(CLOSED_FINAL_AFTER)
                    .unwrap_or(chrono::Duration::hours(24))
        {
            return None;
        }
        return Some(QUIET_POLL_INTERVAL);
    }
    if ci_state == CiState::Pending {
        return Some(PENDING_CI_POLL_INTERVAL);
    }
    if let Some(updated) = updated_at
        && now.signed_duration_since(updated)
            >= chrono::Duration::from_std(QUIET_AFTER).unwrap_or(chrono::Duration::minutes(30))
    {
        return Some(QUIET_POLL_INTERVAL);
    }
    Some(ACTIVE_POLL_INTERVAL)
}

/// Build an aliased GraphQL query for up to `MAX_BATCH_SIZE` PR watch fingerprints.
pub fn build_batched_fingerprint_query(targets: &[PrWatchTarget]) -> (String, Value) {
    let mut decls = Vec::with_capacity(targets.len() * 3);
    let mut fields = Vec::with_capacity(targets.len());
    let mut vars = serde_json::Map::with_capacity(targets.len() * 3);

    for (i, t) in targets.iter().enumerate() {
        decls.push(format!("$o{i}: String!, $n{i}: String!, $p{i}: Int!"));
        fields.push(format!(
            "pr_{i}: repository(owner: $o{i}, name: $n{i}) {{ pullRequest(number: $p{i}) {{ {WATCH_FINGERPRINT_FIELDS} }} }}"
        ));
        vars.insert(format!("o{i}"), Value::String(t.owner.clone()));
        vars.insert(format!("n{i}"), Value::String(t.repo.clone()));
        vars.insert(format!("p{i}"), json!(t.number));
    }

    let query = format!("query({}) {{ {} }}", decls.join(", "), fields.join(" "));
    (query, Value::Object(vars))
}

/// Fetch watch fingerprints for many PRs in batched aliased GraphQL requests
/// (up to 25 PRs per HTTP call).
pub async fn batch_watch_fingerprints(
    client: &GitHubHttpClient,
    targets: &[PrWatchTarget],
    interactive: bool,
) -> Result<HashMap<(String, String, u64), PrWatchFingerprint>, ChangeRequestError> {
    let mut results = HashMap::with_capacity(targets.len());
    for chunk in targets.chunks(MAX_BATCH_SIZE) {
        if chunk.is_empty() {
            continue;
        }
        let (query, vars) = build_batched_fingerprint_query(chunk);
        let response = client.graphql(&query, vars, interactive).await?;
        let data = &response["data"];
        for (i, target) in chunk.iter().enumerate() {
            let pr = &data[format!("pr_{i}")]["pullRequest"];
            if pr.is_null() {
                continue;
            }
            if let Some(fp) = parse_fingerprint(pr) {
                results.insert(
                    (target.owner.clone(), target.repo.clone(), target.number),
                    fp,
                );
            }
        }
    }
    Ok(results)
}

fn parse_fingerprint(pr: &Value) -> Option<PrWatchFingerprint> {
    let state = pr["state"].as_str()?.to_owned();
    let mergeable = pr["mergeable"].as_str().unwrap_or_default().to_owned();
    let head_ref_oid = pr["headRefOid"].as_str().unwrap_or_default().to_owned();
    let updated_at = pr["updatedAt"]
        .as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc));
    let closed_at = pr["closedAt"]
        .as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc));
    let merged_at = pr["mergedAt"]
        .as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc));

    let comment_count = pr["comments"]["totalCount"].as_u64().unwrap_or(0);
    let latest_comment_edit = pr["comments"]["nodes"]
        .as_array()
        .and_then(|nodes| {
            nodes
                .iter()
                .filter_map(|n| n["lastEditedAt"].as_str())
                .max()
        })
        .map(str::to_owned);
    let review_count = pr["reviews"]["totalCount"].as_u64().unwrap_or(0);
    let latest_review_edit = pr["reviews"]["nodes"]
        .as_array()
        .and_then(|nodes| {
            nodes
                .iter()
                .filter_map(|n| n["lastEditedAt"].as_str())
                .max()
        })
        .map(str::to_owned);
    let review_thread_count = pr["reviewThreads"]["totalCount"].as_u64().unwrap_or(0);
    let rollup_state = pr["statusCheckRollup"]["state"]
        .as_str()
        .unwrap_or_default()
        .to_owned();

    let mut check_counts = Vec::new();
    for field in ["checkRunCountsByState", "statusContextCountsByState"] {
        if let Some(arr) = pr["statusCheckRollup"]["contexts"][field].as_array() {
            for item in arr {
                if let (Some(st), Some(cnt)) = (item["state"].as_str(), item["count"].as_u64()) {
                    check_counts.push((format!("{field}:{st}"), cnt));
                }
            }
        }
    }
    check_counts.sort();

    Some(PrWatchFingerprint {
        state,
        mergeable,
        head_ref_oid,
        updated_at,
        closed_at,
        merged_at,
        comment_count,
        latest_comment_edit,
        review_count,
        latest_review_edit,
        review_thread_count,
        rollup_state,
        check_counts,
    })
}

/// Parse `REPO_METADATA_QUERY` response into `RepoMetadata`.
pub fn parse_repo_metadata(response: &Value) -> RepoMetadata {
    let data = &response["data"];
    let viewer_login = data["viewer"]["login"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let repo = &data["repository"];
    let default_branch = repo["defaultBranchRef"]["name"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let mut mentionable = Vec::new();
    if let Some(nodes) = repo["assignableUsers"]["nodes"].as_array() {
        for node in nodes {
            if let Some(login) = node["login"].as_str().filter(|s| !s.is_empty()) {
                mentionable.push(ChangeRequestPerson {
                    login: login.to_owned(),
                    name: node["name"]
                        .as_str()
                        .filter(|s| !s.trim().is_empty())
                        .map(str::to_owned),
                    avatar_url: node["avatarUrl"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned),
                });
            }
        }
    }

    let mut open_prs = Vec::new();
    if let Some(nodes) = repo["pullRequests"]["nodes"].as_array() {
        for node in nodes {
            if node["isCrossRepository"].as_bool().unwrap_or(false) {
                continue;
            }
            if let (Some(number), Some(title), Some(url), Some(head), Some(base)) = (
                node["number"].as_u64(),
                node["title"].as_str(),
                node["url"].as_str(),
                node["headRefName"].as_str(),
                node["baseRefName"].as_str(),
            ) {
                open_prs.push(ChangeRequestStackEntry {
                    number,
                    title: title.to_owned(),
                    url: url.to_owned(),
                    head_ref_name: head.to_owned(),
                    base_ref_name: base.to_owned(),
                    is_draft: node["isDraft"].as_bool().unwrap_or(false),
                });
            }
        }
    }
    let more_open = repo["pullRequests"]["pageInfo"]["hasNextPage"]
        .as_bool()
        .unwrap_or(false);

    RepoMetadata {
        viewer_login,
        default_branch,
        mentionable,
        open_prs,
        more_open,
    }
}

/// Parse `PR_DETAIL_QUERY` response into `ChangeRequestDetail` + optional `updatedAt`/`closedAt`.
pub fn parse_pr_detail(
    response: &Value,
) -> Result<
    (
        ChangeRequestDetail,
        Option<DateTime<Utc>>,
        Option<DateTime<Utc>>,
    ),
    ChangeRequestError,
> {
    let data = &response["data"];
    let pr = &data["repository"]["pullRequest"];
    if pr.is_null() {
        return Err(ChangeRequestError::RepositoryUnavailable);
    }

    let actor = |v: &Value| ChangeRequestActor {
        login: v["login"].as_str().unwrap_or_default().to_owned(),
        avatar_url: v["avatarUrl"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        bot: v["__typename"] == "Bot",
    };

    let head_ref_oid = pr["headRefOid"].as_str().unwrap_or_default().to_owned();
    let base_ref_oid = pr["baseRefOid"].as_str().unwrap_or_default().to_owned();

    let files = pr["files"]["nodes"]
        .as_array()
        .map(|nodes| {
            nodes
                .iter()
                .filter_map(|n| {
                    Some(ChangeRequestFile {
                        path: n["path"].as_str()?.to_owned(),
                        additions: n["additions"].as_u64().unwrap_or(0),
                        deletions: n["deletions"].as_u64().unwrap_or(0),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let comments = pr["comments"]["nodes"]
        .as_array()
        .map(|nodes| {
            nodes
                .iter()
                .map(|n| ChangeRequestComment {
                    id: n["id"].as_str().unwrap_or_default().to_owned(),
                    url: n["url"].as_str().unwrap_or_default().to_owned(),
                    reply_to: None,
                    viewer_did_author: n["viewerDidAuthor"].as_bool().unwrap_or(false),
                    author: actor(&n["author"]),
                    author_association: n["authorAssociation"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                    body: n["body"].as_str().unwrap_or_default().to_owned(),
                    state: String::new(),
                    created_at: n["createdAt"].as_str().unwrap_or_default().to_owned(),
                    submitted_at: String::new(),
                    diff_hunk: String::new(),
                })
                .collect()
        })
        .unwrap_or_default();

    let reviews = pr["reviews"]["nodes"]
        .as_array()
        .map(|nodes| {
            nodes
                .iter()
                .map(|n| ChangeRequestComment {
                    id: n["id"].as_str().unwrap_or_default().to_owned(),
                    url: n["url"].as_str().unwrap_or_default().to_owned(),
                    reply_to: None,
                    viewer_did_author: n["viewerDidAuthor"].as_bool().unwrap_or(false),
                    author: actor(&n["author"]),
                    author_association: n["authorAssociation"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                    body: n["body"].as_str().unwrap_or_default().to_owned(),
                    state: n["state"].as_str().unwrap_or_default().to_owned(),
                    created_at: n["createdAt"].as_str().unwrap_or_default().to_owned(),
                    submitted_at: n["submittedAt"].as_str().unwrap_or_default().to_owned(),
                    diff_hunk: String::new(),
                })
                .collect()
        })
        .unwrap_or_default();

    let commits = pr["commits"]["nodes"].as_array().map(|nodes| {
        nodes
            .iter()
            .filter_map(|n| {
                let c = &n["commit"];
                let oid = c["oid"].as_str()?.to_owned();
                let authors = c["authors"]["nodes"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .map(|item| ChangeRequestCommitAuthor {
                                login: item["user"]["login"].as_str().map(str::to_owned),
                                name: item["name"].as_str().map(str::to_owned),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Some(ChangeRequestCommit {
                    oid,
                    message_headline: c["messageHeadline"].as_str().unwrap_or_default().to_owned(),
                    authored_date: c["authoredDate"].as_str().unwrap_or_default().to_owned(),
                    committed_date: c["committedDate"].as_str().unwrap_or_default().to_owned(),
                    authors,
                    additions: c["additions"].as_u64(),
                    deletions: c["deletions"].as_u64(),
                })
            })
            .collect()
    });

    let mut checks = Vec::new();
    if let Some(nodes) = pr["statusCheckRollup"]["contexts"]["nodes"].as_array() {
        for n in nodes {
            if let Some(name) = n["name"].as_str() {
                checks.push(ChangeRequestCheck {
                    database_id: n["databaseId"].as_u64(),
                    started_at: n["startedAt"].as_str().unwrap_or_default().to_owned(),
                    completed_at: n["completedAt"].as_str().unwrap_or_default().to_owned(),
                    name: name.to_owned(),
                    context: String::new(),
                    status: n["status"].as_str().unwrap_or_default().to_owned(),
                    conclusion: n["conclusion"].as_str().unwrap_or_default().to_owned(),
                    state: String::new(),
                    details_url: n["detailsUrl"].as_str().unwrap_or_default().to_owned(),
                    target_url: String::new(),
                });
            } else if let Some(context) = n["context"].as_str() {
                checks.push(ChangeRequestCheck {
                    database_id: None,
                    started_at: String::new(),
                    completed_at: String::new(),
                    name: String::new(),
                    context: context.to_owned(),
                    status: String::new(),
                    conclusion: String::new(),
                    state: n["state"].as_str().unwrap_or_default().to_owned(),
                    details_url: String::new(),
                    target_url: n["targetUrl"].as_str().unwrap_or_default().to_owned(),
                });
            }
        }
    }

    let rollup = &pr["statusCheckRollup"];
    let rollup_commit_oid = rollup["commit"]["oid"].as_str();
    let rollup_matches_head = valid_head_oid(&head_ref_oid)
        && rollup_commit_oid.is_none_or(|oid| oid == head_ref_oid.as_str());

    let ci = if !rollup_matches_head {
        checks.clear();
        ChangeRequestCi::default()
    } else if rollup.is_null() {
        ChangeRequestCi::from_checks(&checks)
    } else {
        let mut state = match rollup["state"].as_str() {
            Some("SUCCESS") => CiState::Passed,
            Some("FAILURE" | "ERROR") => CiState::Failed,
            Some("PENDING" | "EXPECTED") => CiState::Pending,
            _ => ChangeRequestCi::from_checks(&checks).state,
        };
        let contexts = &rollup["contexts"];
        let mut any_failed = false;
        for field in ["checkRunCountsByState", "statusContextCountsByState"] {
            if let Some(arr) = contexts[field].as_array() {
                for item in arr {
                    if item["count"].as_u64().unwrap_or(0) > 0
                        && item["state"]
                            .as_str()
                            .is_some_and(zuse_protocol::change_request_assessment::check_failed)
                    {
                        any_failed = true;
                    }
                }
            }
        }
        if any_failed {
            state = CiState::Failed;
        }
        let total_count = contexts["totalCount"]
            .as_u64()
            .unwrap_or(checks.len() as u64);
        ChangeRequestCi { state, total_count }
    };

    let viewer_did_author = pr["viewerDidAuthor"].as_bool();
    let viewer_review_requested = if !pr["viewerLatestReviewRequest"].is_null() {
        Some(true)
    } else if pr["reviewRequests"]["pageInfo"]["hasNextPage"]
        .as_bool()
        .unwrap_or(false)
    {
        None
    } else {
        Some(false)
    };

    let head_repository = pr["headRepository"]["nameWithOwner"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(|s| ChangeRequestHeadRepository {
            name_with_owner: s.to_owned(),
        });

    let auto_merge_request = pr["autoMergeRequest"]["mergeMethod"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(|s| ChangeRequestAutoMerge {
            merge_method: s.to_owned(),
        });

    let viewer_login = data["viewer"]["login"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let updated_at = pr["updatedAt"]
        .as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc));
    let closed_at = pr["closedAt"]
        .as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc));

    let detail = ChangeRequestDetail {
        title: pr["title"].as_str().unwrap_or_default().to_owned(),
        body: pr["body"].as_str().unwrap_or_default().to_owned(),
        url: pr["url"].as_str().unwrap_or_default().to_owned(),
        number: pr["number"].as_u64().ok_or(ChangeRequestError::Decode)?,
        author: actor(&pr["author"]),
        base_ref_name: pr["baseRefName"].as_str().unwrap_or_default().to_owned(),
        base_ref_oid,
        head_ref_name: pr["headRefName"].as_str().unwrap_or_default().to_owned(),
        head_ref_oid,
        head_repository,
        ci,
        viewer_did_author,
        viewer_review_requested,
        state: pr["state"].as_str().unwrap_or_default().to_owned(),
        is_draft: pr["isDraft"].as_bool().unwrap_or(false),
        review_decision: pr["reviewDecision"].as_str().unwrap_or_default().to_owned(),
        mergeable: pr["mergeable"].as_str().unwrap_or_default().to_owned(),
        additions: pr["additions"].as_u64().unwrap_or(0),
        deletions: pr["deletions"].as_u64().unwrap_or(0),
        comments,
        reviews,
        review_threads: None,
        files,
        status_check_rollup: checks,
        commits,
        auto_merge_request,
        viewer_login,
        mentionable: Vec::new(),
        stack: Vec::new(),
        stack_partial: false,
    };

    Ok((detail, updated_at, closed_at))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batched_fingerprint_query_aliases_each_pr() {
        let targets = vec![
            PrWatchTarget {
                owner: "opcodehq".into(),
                repo: "zuse".into(),
                number: 101,
            },
            PrWatchTarget {
                owner: "opcodehq".into(),
                repo: "zuse".into(),
                number: 202,
            },
        ];
        let (query, vars) = build_batched_fingerprint_query(&targets);
        assert!(query.contains("pr_0: repository(owner: $o0, name: $n0)"));
        assert!(query.contains("pr_1: repository(owner: $o1, name: $n1)"));
        assert_eq!(vars["o0"], "opcodehq");
        assert_eq!(vars["p0"], 101);
        assert_eq!(vars["p1"], 202);
    }

    #[test]
    fn poll_interval_decays_for_quiet_closed_and_merged_prs() {
        let now = Utc::now();
        // Merged PR stops polling.
        assert_eq!(
            next_poll_interval("MERGED", CiState::Passed, Some(now), Some(now), now),
            None
        );
        // Closed > 24h stops polling.
        let old = now - chrono::Duration::hours(25);
        assert_eq!(
            next_poll_interval("CLOSED", CiState::Passed, Some(old), Some(old), now),
            None
        );
        // Pending CI polls fast.
        assert_eq!(
            next_poll_interval("OPEN", CiState::Pending, Some(old), None, now),
            Some(PENDING_CI_POLL_INTERVAL)
        );
        // Quiet open PR (>30m untouched) drops to 5 min.
        let quiet = now - chrono::Duration::minutes(45);
        assert_eq!(
            next_poll_interval("OPEN", CiState::Passed, Some(quiet), None, now),
            Some(QUIET_POLL_INTERVAL)
        );
        // Active open PR polls every 60s.
        let fresh = now - chrono::Duration::minutes(5);
        assert_eq!(
            next_poll_interval("OPEN", CiState::Passed, Some(fresh), None, now),
            Some(ACTIVE_POLL_INTERVAL)
        );
    }
}
