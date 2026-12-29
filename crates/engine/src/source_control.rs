//! Pure source-control remote and branch normalization.
//!
//! Process execution and provider calls intentionally live outside this layer so
//! remote parsing and head selector construction remain deterministic and testable.

#[path = "source_control_ci.rs"]
mod ci;
#[path = "source_control_create.rs"]
mod create;
#[path = "source_control_creation_sources.rs"]
mod creation_sources;
#[path = "source_control_launcher.rs"]
mod launcher;
#[path = "pull_request_flows/mod.rs"]
pub mod pull_request_flows;
#[path = "pull_request_review/mod.rs"]
pub mod pull_request_review;
#[path = "source_control_review_threads.rs"]
mod review_threads;
#[path = "source_control_stack_merge.rs"]
mod stack_merge;
pub(crate) use create::NewPullRequest;
pub use launcher::GitHubCommandLauncher;

use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

use zuse_protocol::{
    ChangeRequestListItem, ChangeRequestMergeability, ChangeRequestReviewDecision,
    ChangeRequestState, ChangeRequestSummary,
};

const GIT_TIMEOUT: Duration = Duration::from_secs(10);
const GITHUB_TIMEOUT: Duration = Duration::from_secs(20);
const GIT_OUTPUT_LIMIT: usize = 64 * 1024;
/// `ssh -G` only reads configuration; it never connects.
const SSH_CONFIG_TIMEOUT: Duration = Duration::from_secs(3);
/// `repository()` follows renames: the old name resolves to the current one.
const GITHUB_REPOSITORY_QUERY: &str = "query($owner: String!, $name: String!) { repository(owner: $owner, name: $name) { nameWithOwner } }";
const GITHUB_OUTPUT_LIMIT: usize = 1024 * 1024;
const GITHUB_RESULT_LIMIT: &str = "20";
const GITHUB_JSON_FIELDS: &str = "number,title,url,state,baseRefName,headRefName,updatedAt,isCrossRepository,headRepositoryOwner,isDraft,reviewDecision";
const GITHUB_SEARCH_QUERY: &str = "query($search: String!, $owner: String!, $name: String!, $after: String) { repository(owner: $owner, name: $name) { nameWithOwner } search(query: $search, type: ISSUE, first: 50, after: $after) { issueCount pageInfo { hasNextPage endCursor } nodes { ... on PullRequest { author { login avatarUrl(size: 64) } headRefOid viewerDidAuthor viewerLatestReviewRequest { id } reviewRequests(first: 100) { nodes { id } pageInfo { hasNextPage } } statusCheckRollup { commit { oid } state contexts { totalCount checkRunCountsByState { state count } statusContextCountsByState { state count } } } number title url state isDraft mergeable reviewDecision createdAt updatedAt additions deletions repository { nameWithOwner } } } } }";

const GITHUB_PR_METADATA_QUERY: &str = "query($owner: String!, $name: String!, $number: Int!) { viewer { login } repository(owner: $owner, name: $name) { assignableUsers(first: 100) { nodes { login name avatarUrl(size: 64) } } defaultBranchRef { name } pullRequests(states: OPEN, first: 100, orderBy: { field: UPDATED_AT, direction: DESC }) { pageInfo { hasNextPage } nodes { number title url headRefName baseRefName isDraft isCrossRepository } } pullRequest(number: $number) { author { login avatarUrl(size: 64) } comments(first: 100) { nodes { author { __typename login avatarUrl(size: 64) } } } reviews(first: 100) { nodes { author { __typename login avatarUrl(size: 64) } } } headRefOid baseRefOid commits(first: 100) { nodes { commit { oid additions deletions } } } viewerDidAuthor viewerLatestReviewRequest { id } reviewRequests(first: 100) { nodes { id } pageInfo { hasNextPage } } statusCheckRollup { commit { oid } state contexts(first: 100) { nodes { ... on CheckRun { name status conclusion detailsUrl databaseId startedAt completedAt } ... on StatusContext { context state targetUrl } } totalCount checkRunCountsByState { state count } statusContextCountsByState { state count } } } } } }";

fn remove_nulls(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(map) => {
            map.retain(|_, v| !v.is_null());
            for v in map.values_mut() {
                remove_nulls(v);
            }
        }
        serde_json::Value::Array(items) => {
            for v in items {
                remove_nulls(v);
            }
        }
        _ => {}
    }
}

/// GitHub connection cursors are short opaque base64 tokens. Anything else is
/// rejected before it reaches the provider.
pub fn valid_page_cursor(cursor: &str) -> bool {
    (1..=256).contains(&cursor.len())
        && cursor
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+/=_-:".contains(&b))
}

/// Strictly one repository; reject search qualifiers and unscoped requests.
pub fn valid_pr_repository(repository: &str) -> bool {
    let parts: Vec<_> = repository.split('/').collect();
    parts.len() == 2
        && parts.iter().all(|part| {
            !part.is_empty()
                && *part != "."
                && *part != ".."
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
}

type PrResult = Result<serde_json::Value, ChangeRequestError>;
type PrFetch = futures::future::Shared<futures::future::BoxFuture<'static, PrResult>>;

#[derive(Default)]
struct PrRequestCache {
    entries: Vec<(String, Instant, PrResult)>,
    /// Reads awaiting GitHub, joined by identical requests. The id tells a
    /// finishing read whether a write has replaced or dropped it meanwhile.
    in_flight: std::collections::HashMap<String, (u64, PrFetch)>,
    next_fetch: u64,
    rate_limited_at: Option<(String, Instant)>,
}

/// Repository identity extracted from a Git remote URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRemote {
    pub host: String,
    pub owner: String,
    pub repository: String,
}

/// Normalized branch context used to query a change request provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchHeadContext {
    pub local_branch: String,
    pub upstream_ref: Option<String>,
    pub remote_name: Option<String>,
    pub remote_url: Option<String>,
    pub host: Option<String>,
    pub repository: Option<String>,
    pub owner: Option<String>,
    pub head_branch: String,
    pub head_selectors: Vec<String>,
}

/// Git metadata needed by a provider to resolve a branch's change request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckoutSourceContext {
    pub checkout_root: PathBuf,
    pub branch: BranchHeadContext,
    pub default_branch: Option<String>,
}

/// A provider lookup paired with the exact Git context that produced it.
#[derive(Debug, Clone, PartialEq)]
pub struct ChangeRequestResolution {
    pub source: CheckoutSourceContext,
    pub change_request: Option<ChangeRequestSummary>,
}

/// Safe, provider-facing failure classes. These variants never contain command output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ChangeRequestError {
    #[error("Git repository context is unavailable")]
    RepositoryUnavailable,
    #[error("GitHub is unavailable for this repository")]
    UnsupportedRepository,
    #[error("GitHub CLI is not installed")]
    CliUnavailable,
    #[error("GitHub CLI is out of date. Update gh, then try again.")]
    CliOutdated,
    #[error("GitHub CLI is not authenticated for this host")]
    Authentication,
    #[error("GitHub API rate limit reached")]
    RateLimited,
    #[error("GitHub request timed out")]
    Timeout,
    #[error("GitHub returned an invalid response")]
    Decode,
    #[error("GitHub request failed")]
    CommandFailed,
}

/// Provider boundary shared by the checkout badge and future source-control views.
#[async_trait]
pub trait ChangeRequestProvider: Send + Sync {
    fn provider(&self) -> &'static str;

    async fn find_for_branch(
        &self,
        source: &CheckoutSourceContext,
    ) -> Result<Option<ChangeRequestSummary>, ChangeRequestError>;
}

/// Checkout inspection plus provider resolution, injectable for cache/service tests.
#[async_trait]
pub trait CheckoutChangeRequestLookup: Send + Sync {
    fn share_checkout_inspection(&self) -> bool {
        false
    }
    async fn credential_scope(&self) -> String {
        String::new()
    }
    async fn persistence_scope(&self) -> Option<String> {
        None
    }
    async fn inspect_checkout(
        &self,
        cwd: &Path,
    ) -> Result<CheckoutSourceContext, ChangeRequestError>;

    async fn resolve_github_source(
        &self,
        source: &CheckoutSourceContext,
    ) -> Result<Option<ChangeRequestSummary>, ChangeRequestError>;
}

/// Host-side resolver. All subprocesses run on the device that owns `cwd`.
#[derive(Clone)]
pub struct ChangeRequestResolver {
    inspector: GitCheckoutInspector,
    github: GitHubCli,
}

impl ChangeRequestResolver {
    pub fn new() -> Self {
        let runner: Arc<dyn ProcessRunner> = Arc::new(SystemProcessRunner);
        Self {
            inspector: GitCheckoutInspector::new(runner.clone()),
            github: GitHubCli::with_runner(runner),
        }
    }

    /// Resolve just the selected checkout's identity. Local only: no provider
    /// lookup, repository enumeration, or remote transport. The slug is the
    /// remote's as written, which may predate a repository rename; the board
    /// adopts GitHub's canonical name once its first page loads.
    pub async fn repository_for_checkout(&self, cwd: &Path) -> Option<String> {
        let remote_url = match self.inspect_checkout(cwd).await {
            Ok(source) => source.branch.remote_url?,
            // An unborn or detached checkout still has a useful origin.
            Err(_) => {
                self.inspector
                    .git_optional(cwd, &["remote", "get-url", "origin"])
                    .await?
            }
        };
        self.github_slug(&remote_url).await
    }

    /// Match a PR's repository against every fetch remote. A fork's origin
    /// stays the board's default identity, while upstream is a valid handoff.
    /// Remote URLs are read with local Git only; a remote is never contacted.
    /// When no remote names the repository as written, `github` resolves each
    /// remote's slug to GitHub's canonical name, so a checkout cloned before a
    /// rename (`acme/old` → `acme/new`) still matches.
    pub async fn matching_repository_for_checkout(
        &self,
        cwd: &Path,
        repository: &str,
        github: &GitHubCli,
    ) -> Option<String> {
        if !valid_pr_repository(repository) {
            return None;
        }
        let remotes = self.inspector.git_optional(cwd, &["remote"]).await?;
        let mut slugs = Vec::new();
        for name in remotes.lines().filter(|name| !name.is_empty()) {
            let Some(urls) = self
                .inspector
                .git_optional(cwd, &["remote", "get-url", "--all", "--", name])
                .await
            else {
                continue;
            };
            for url in urls.lines() {
                if let Some(slug) = self.github_slug(url).await {
                    if slug.eq_ignore_ascii_case(repository) {
                        return Some(slug);
                    }
                    if !slugs
                        .iter()
                        .any(|seen: &String| seen.eq_ignore_ascii_case(&slug))
                    {
                        slugs.push(slug);
                    }
                }
            }
        }
        for slug in slugs {
            if let Some(canonical) = github.canonical_repository(&slug).await
                && canonical.eq_ignore_ascii_case(repository)
            {
                return Some(canonical);
            }
        }
        None
    }

    /// `owner/name` for a remote on github.com. An SSH remote may name a
    /// host alias from `~/.ssh/config` (`git@github-work:acme/zuse.git`);
    /// `ssh -G` resolves it locally without connecting.
    async fn github_slug(&self, remote_url: &str) -> Option<String> {
        let remote = parse_git_remote(remote_url)?;
        let slug = format!("{}/{}", remote.owner, remote.repository);
        if remote.host.eq_ignore_ascii_case("github.com") {
            return Some(slug);
        }
        if !is_ssh_remote(remote_url) || !valid_ssh_alias(&remote.host) {
            return None;
        }
        let output = self
            .inspector
            .runner
            .run(ProcessRequest {
                program: "ssh".into(),
                args: vec!["-G".into(), remote.host.clone()],
                stdin: None,
                cwd: None,
                env: Vec::new(),
                timeout: SSH_CONFIG_TIMEOUT,
                output_limit: GIT_OUTPUT_LIMIT,
            })
            .await
            .ok()?;
        if !output.success || output.stdout_truncated {
            return None;
        }
        ssh_config_hostname(&String::from_utf8_lossy(&output.stdout))
            .is_some_and(|host| host.eq_ignore_ascii_case("github.com"))
            .then_some(slug)
    }

    pub async fn resolve_github(
        &self,
        cwd: &Path,
    ) -> Result<ChangeRequestResolution, ChangeRequestError> {
        let source = self.inspect_checkout(cwd).await?;
        let change_request = self.resolve_github_source(&source).await?;
        Ok(ChangeRequestResolution {
            source,
            change_request,
        })
    }

    /// Inspect Git separately so callers can key caches before a provider request.
    pub async fn inspect_checkout(
        &self,
        cwd: &Path,
    ) -> Result<CheckoutSourceContext, ChangeRequestError> {
        self.inspector.inspect(cwd).await
    }

    /// Resolve an already-inspected checkout without repeating Git subprocesses.
    pub async fn resolve_github_source(
        &self,
        source: &CheckoutSourceContext,
    ) -> Result<Option<ChangeRequestSummary>, ChangeRequestError> {
        if source.branch.host.is_none()
            || source.branch.owner.is_none()
            || source.branch.repository.is_none()
        {
            return Err(ChangeRequestError::UnsupportedRepository);
        }
        self.github.find_for_branch(source).await
    }
}

impl Default for ChangeRequestResolver {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl CheckoutChangeRequestLookup for ChangeRequestResolver {
    fn share_checkout_inspection(&self) -> bool {
        true
    }
    async fn credential_scope(&self) -> String {
        self.github.credential_scope().await
    }
    async fn persistence_scope(&self) -> Option<String> {
        self.github.store_account().await
    }
    async fn inspect_checkout(
        &self,
        cwd: &Path,
    ) -> Result<CheckoutSourceContext, ChangeRequestError> {
        ChangeRequestResolver::inspect_checkout(self, cwd).await
    }

    async fn resolve_github_source(
        &self,
        source: &CheckoutSourceContext,
    ) -> Result<Option<ChangeRequestSummary>, ChangeRequestError> {
        ChangeRequestResolver::resolve_github_source(self, source).await
    }
}

/// When the active `gh` account was read, and its login.
type AccountRead = (Instant, Option<String>);

/// A watched pull request's last good read: its detail, when it was last
/// updated and closed, and whether its ETag validators match it.
type WatchedDetail = (
    serde_json::Value,
    Option<DateTime<Utc>>,
    Option<DateTime<Utc>>,
    bool,
);

/// GitHub provider backed by the host's existing `gh` installation and auth.
#[derive(Clone)]
pub struct GitHubCli {
    runner: Arc<dyn ProcessRunner>,
    managed_launcher: Option<GitHubCommandLauncher>,
    /// Direct HTTP transport (header-driven quota, ETag 304, GitHub App + `gh` fallback).
    /// `None` when a custom mock `ProcessRunner` is injected in tests.
    http: Option<crate::github_http::GitHubHttpClient>,
    /// 5-minute per-repository cache for `REPO_METADATA_QUERY` (`assignableUsers`, open PRs).
    repo_metadata_cache: Arc<
        tokio::sync::Mutex<
            std::collections::HashMap<String, (Instant, crate::github_graphql::RepoMetadata)>,
        >,
    >,
    pr_cache: Arc<tokio::sync::Mutex<PrRequestCache>>,
    /// The board's on-disk first pages. `None` keeps everything in memory
    /// (tests, and engines without a data directory).
    store: Option<crate::change_request_store::ChangeRequestStore>,
    /// The active `gh` account and when it was read, keying the store.
    account: Arc<tokio::sync::Mutex<Option<AccountRead>>>,
    account_scope: Arc<tokio::sync::Mutex<String>>,
    refresh: crate::source_control_refresh::RefreshHub,
    read_slots: Arc<tokio::sync::Semaphore>,
}

impl GitHubCli {
    /// Opaque, memory-only namespace. Never store credentials or share results
    /// across an external `gh auth switch` or environment-token change.
    pub(crate) async fn credential_scope(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        for name in [
            "GH_TOKEN",
            "GITHUB_TOKEN",
            "GH_HOST",
            "GH_CONFIG_DIR",
            "XDG_CONFIG_HOME",
        ] {
            hash.update(name);
            hash.update([0]);
            if let Some(value) = std::env::var_os(name) {
                hash.update(value.to_string_lossy().as_bytes());
            }
            hash.update([0]);
        }
        let config = std::env::var_os("GH_CONFIG_DIR")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("XDG_CONFIG_HOME")
                    .map(PathBuf::from)
                    .map(|p| p.join("gh"))
            })
            .or_else(|| {
                std::env::var_os("APPDATA")
                    .filter(|_| cfg!(windows))
                    .map(|p| PathBuf::from(p).join("GitHub CLI"))
            })
            .or_else(|| Some(crate::repos::home_dir().join(".config/gh")));
        if let Some(config) = config
            && let Ok(file) = tokio::fs::File::open(config.join("hosts.yml")).await
        {
            let mut bytes = Vec::new();
            let _ = file.take(1024 * 1024).read_to_end(&mut bytes).await;
            hash.update(bytes);
        }
        crate::repos::hex(&hash.finalize())
    }

    pub(crate) async fn uncached_summary(&self, url: &str) -> PrResult {
        let url = validated_pull_request_url(url)?;
        self.fetch_summary_data(&url, false, true).await
    }

    pub(crate) async fn summary_request(&self, url: &str, refresh: bool) -> PrResult {
        self.summary_request_with_origin(url, refresh, true).await
    }

    async fn summary_request_with_origin(
        &self,
        url: &str,
        refresh: bool,
        interactive: bool,
    ) -> PrResult {
        let url = validated_pull_request_url(url)?;
        let github = self.clone();
        self.cached_pr_request(format!("summary:{url}"), refresh, async move {
            github.fetch_summary_data(&url, false, interactive).await
        })
        .await
    }

    pub(crate) async fn invalidate_pr_cache(&self) {
        let mut cache = self.pr_cache.lock().await;
        cache.entries.clear();
        cache.in_flight.clear();
    }

    /// Drop every read of a pull request that a write made stale, and have
    /// whoever watches it read again.
    async fn retire_pull_request(&self, url: &str) {
        // GitHub doesn't mind the case of a repository's name, so the same one
        // may have been read under another spelling.
        let url = url.to_ascii_lowercase();
        let about = |key: &str| key.to_ascii_lowercase().contains(&url);
        if let Some(client) = self.direct_http()
            && let Some((owner, name, number)) = parse_pr_url_parts(&url)
        {
            client
                .invalidate_etags(&format!("repos/{owner}/{name}/pulls/{number}"))
                .await;
        }
        let mut cache = self.pr_cache.lock().await;
        cache.entries.retain(|entry| !about(&entry.0));
        cache.in_flight.retain(|key, _| !about(key));
        drop(cache);
        self.invalidate_watches();
    }

    /// Direct HTTP client when running locally (never bypasses a required cloud managed launcher or test mocks).
    pub(crate) fn direct_http(&self) -> Option<&crate::github_http::GitHubHttpClient> {
        if self
            .managed_launcher
            .as_ref()
            .is_some_and(|launcher| launcher.is_required())
        {
            return None;
        }
        self.http.as_ref()
    }

    pub(crate) async fn batch_watch_fingerprints(
        &self,
        targets: &[crate::github_graphql::PrWatchTarget],
        interactive: bool,
    ) -> Result<
        std::collections::HashMap<(String, String, u64), crate::github_graphql::PrWatchFingerprint>,
        ChangeRequestError,
    > {
        let Some(client) = self.direct_http() else {
            return Err(ChangeRequestError::CommandFailed);
        };
        crate::github_graphql::batch_watch_fingerprints(client, targets, interactive).await
    }

    pub(crate) async fn watch_detail(
        &self,
        url: &str,
    ) -> Result<
        tokio::sync::watch::Receiver<zuse_protocol::git_workspace::SourceControlFrame>,
        ChangeRequestError,
    > {
        let url = validated_pull_request_url(url)?;
        let scope = self.credential_scope().await;
        let github = self.clone();
        let last_good: Arc<tokio::sync::Mutex<Option<WatchedDetail>>> =
            Arc::new(tokio::sync::Mutex::new(None));
        Ok(self.refresh.watch(format!("pr:{url}:{scope}"), move || {
            let github = github.clone();
            let url = url.clone();
            let scope = scope.clone();
            let last_good = last_good.clone();
            async move {
                if github.credential_scope().await != scope {
                    return Err(
                        "Account changed. Reopen this pull request to load the current account."
                            .into(),
                    );
                }
                // Zero-cost ETag 304 revalidation before spending GraphQL quota.
                // Only reuse `last_good` when the validators belong to that successful snapshot.
                if let Some(client) = github.direct_http()
                    && let Some((owner, repo, number)) = parse_pr_url_parts(&url)
                {
                    let baseline = last_good.lock().await.clone();
                    if let Some((cached_value, updated_at, closed_at, synced)) = baseline
                        && synced
                    {
                        match client
                            .revalidate_pr_checks(&format!("{owner}/{repo}"), number, false)
                            .await
                        {
                            Ok(crate::github_http::ChecksRevalidation::Unchanged { .. }) => {
                                if let Ok(detail) =
                                    serde_json::from_value::<zuse_protocol::ChangeRequestDetail>(
                                        cached_value.clone(),
                                    )
                                {
                                    let delay = crate::github_graphql::next_poll_interval(
                                        &detail.state,
                                        detail.ci.state,
                                        updated_at,
                                        closed_at,
                                        chrono::Utc::now(),
                                    )
                                    .unwrap_or(Duration::from_secs(600));
                                    return Ok((cached_value, delay));
                                }
                            }
                            Ok(crate::github_http::ChecksRevalidation::Changed { .. }) => {
                                if let Some(entry) = last_good.lock().await.as_mut() {
                                    entry.3 = false;
                                }
                            }
                            Err(ChangeRequestError::RateLimited) => {
                                return Err(ChangeRequestError::RateLimited.to_string());
                            }
                            Err(_) => {}
                        }
                    }
                }
                let value = github
                    .summary_request_with_origin(&url, true, false)
                    .await
                    .map_err(|e| e.to_string())?;
                if github.credential_scope().await != scope {
                    return Err(
                        "Account changed. Reopen this pull request to load the current account."
                            .into(),
                    );
                }
                let detail: zuse_protocol::ChangeRequestDetail =
                    serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
                let now = chrono::Utc::now();
                let updated_at = detail
                    .activity_comments()
                    .filter_map(|c| {
                        let ts = if c.submitted_at.is_empty() {
                            &c.created_at
                        } else {
                            &c.submitted_at
                        };
                        chrono::DateTime::parse_from_rfc3339(ts)
                            .ok()
                            .map(|d| d.with_timezone(&chrono::Utc))
                    })
                    .max();
                let synced = if let Some(client) = github.direct_http()
                    && let Some((owner, repo, number)) = parse_pr_url_parts(&url)
                {
                    client
                        .revalidate_pr_checks(&format!("{owner}/{repo}"), number, false)
                        .await
                        .is_ok()
                } else {
                    false
                };
                *last_good.lock().await = Some((value.clone(), updated_at, None, synced));
                let delay = crate::github_graphql::next_poll_interval(
                    &detail.state,
                    detail.ci.state,
                    updated_at,
                    None,
                    now,
                )
                .unwrap_or(Duration::from_secs(600));
                Ok((value, delay))
            }
        }))
    }

    pub(crate) fn invalidate_watches(&self) {
        self.refresh.invalidate("pr:");
    }
    pub async fn project_auth_status(
        &self,
    ) -> zuse_protocol::project_creation::GithubProjectStatus {
        let result = self
            .runner
            .run(ProcessRequest {
                args: vec![
                    "auth".into(),
                    "status".into(),
                    "--hostname".into(),
                    "github.com".into(),
                ],
                ..github_request()
            })
            .await;
        zuse_protocol::project_creation::GithubProjectStatus {
            installed: !matches!(result, Err(ProcessRunError::Spawn(io::ErrorKind::NotFound))),
            authenticated: result.is_ok_and(|output| output.success),
        }
    }

    pub async fn project_repositories(
        &self,
        page: u32,
    ) -> Result<zuse_protocol::project_creation::GithubProjectRepositories, String> {
        if !(1..=1000).contains(&page) {
            return Err("Invalid repository page".into());
        }
        let output = self.runner.run(ProcessRequest { args: vec!["api".into(), "--method".into(), "GET".into(), format!("user/repos?affiliation=owner,collaborator,organization_member&sort=updated&per_page=50&page={page}")], ..github_request() }).await.map_err(|e| classify_run_error(e).to_string())?;
        if !output.success {
            return Err(classify_github_failure(&output.stderr).to_string());
        }
        if output.stdout_truncated {
            return Err("GitHub repository response is too large".into());
        }
        crate::project_creation::decode_github_repositories(&output.stdout, page)
    }

    /// Shared across RPC clients on this engine. Simultaneous identical reads
    /// share one provider call; distinct reads run side by side. The read runs
    /// detached, so it completes and is cached even when every caller has gone
    /// away. Never retry here.
    async fn cached_pr_request<F>(&self, key: String, refresh: bool, fetch: F) -> PrResult
    where
        F: std::future::Future<Output = PrResult> + Send + 'static,
    {
        use futures::FutureExt;
        let scope = self.credential_scope().await;
        let key = format!("{key}:auth:{scope}");
        let mut cache = self.pr_cache.lock().await;
        if let Some(index) = cache.entries.iter().position(|entry| entry.0 == key) {
            let entry = cache.entries.remove(index);
            let ttl = match &entry.2 {
                Err(ChangeRequestError::RateLimited) if self.direct_http().is_some() => {
                    Duration::ZERO
                }
                Err(ChangeRequestError::RateLimited) => Duration::from_secs(15 * 60),
                // An explicit retry always reaches GitHub again.
                Err(_) if refresh => Duration::ZERO,
                Err(_) => Duration::from_secs(60),
                Ok(_) if refresh => Duration::from_secs(15),
                Ok(_) => Duration::from_secs(5 * 60),
            };
            let fresh = entry.1.elapsed() < ttl;
            let result = entry.2.clone();
            cache.entries.push(entry);
            if fresh {
                return result;
            }
        }
        if self.direct_http().is_none()
            && cache.rate_limited_at.as_ref().is_some_and(|(account, at)| {
                account == &scope && at.elapsed() < Duration::from_secs(15 * 60)
            })
        {
            return Err(ChangeRequestError::RateLimited);
        }
        let pending = match cache.in_flight.get(&key) {
            Some((_, pending)) => pending.clone(),
            None => {
                let id = cache.next_fetch;
                cache.next_fetch += 1;
                let shared = self.pr_cache.clone();
                let task_key = key.clone();
                let task = tokio::spawn(async move {
                    let result = std::panic::AssertUnwindSafe(fetch)
                        .catch_unwind()
                        .await
                        .unwrap_or(Err(ChangeRequestError::CommandFailed));
                    let mut cache = shared.lock().await;
                    if matches!(result, Err(ChangeRequestError::RateLimited)) {
                        cache.rate_limited_at = Some((scope, Instant::now()));
                    }
                    if cache
                        .in_flight
                        .get(&task_key)
                        .is_some_and(|(current, _)| *current == id)
                    {
                        cache.in_flight.remove(&task_key);
                        cache.entries.retain(|entry| entry.0 != task_key);
                        cache
                            .entries
                            .push((task_key, Instant::now(), result.clone()));
                        if cache.entries.len() > 256 {
                            let _ = cache.entries.remove(0);
                        }
                    }
                    result
                });
                let pending =
                    async move { task.await.unwrap_or(Err(ChangeRequestError::CommandFailed)) }
                        .boxed()
                        .shared();
                cache.in_flight.insert(key, (id, pending.clone()));
                pending
            }
        };
        drop(cache);
        pending.await
    }

    pub async fn detail(
        &self,
        url: &str,
        refresh: bool,
    ) -> Result<zuse_protocol::ChangeRequestDetail, ChangeRequestError> {
        serde_json::from_value(self.detail_request(url, false, refresh, None, None).await?)
            .map_err(|_| ChangeRequestError::Decode)
    }

    pub async fn diff(&self, url: &str, refresh: bool) -> Result<String, ChangeRequestError> {
        serde_json::from_value(self.detail_request(url, true, refresh, None, None).await?)
            .map_err(|_| ChangeRequestError::Decode)
    }

    pub(crate) async fn commit_diff_request(
        &self,
        url: &str,
        oid: &str,
        refresh: bool,
    ) -> PrResult {
        let url = validated_pull_request_url(url)?;
        if !zuse_protocol::change_request_assessment::valid_head_oid(oid) {
            return Err(ChangeRequestError::Decode);
        }
        let oid = oid.to_owned();
        let github = self.clone();
        let key = format!("commit-diff:{url}:{oid}");
        self.cached_pr_request(key, refresh, async move {
            let _slot = github
                .read_slots
                .acquire()
                .await
                .map_err(|_| ChangeRequestError::CommandFailed)?;
            let parsed = reqwest::Url::parse(&url).map_err(|_| ChangeRequestError::Decode)?;
            let parts: Vec<_> = parsed.path().trim_matches('/').split('/').collect();
            let output = github
                .runner
                .run(ProcessRequest {
                    args: vec![
                        "api".into(),
                        format!("repos/{}/{}/commits/{oid}", parts[0], parts[1]),
                        "-H".into(),
                        "Accept: application/vnd.github.diff".into(),
                    ],
                    ..github_request()
                })
                .await
                .map_err(classify_run_error)?;
            if !output.success {
                return Err(classify_github_failure(&output.stderr));
            }
            if output.stdout_truncated {
                return Err(ChangeRequestError::Decode);
            }
            Ok(serde_json::Value::String(
                String::from_utf8_lossy(&output.stdout).into_owned(),
            ))
        })
        .await
    }

    pub(crate) async fn detail_request(
        &self,
        url: &str,
        diff: bool,
        refresh: bool,
        head: Option<&str>,
        base: Option<&str>,
    ) -> Result<serde_json::Value, ChangeRequestError> {
        let url = validated_pull_request_url(url)?;
        for oid in [head, base].into_iter().flatten() {
            if !zuse_protocol::change_request_assessment::valid_head_oid(oid) {
                return Err(ChangeRequestError::Decode);
            }
        }
        let github = self.clone();
        // A board that observed a new revision must never join an older
        // in-flight read or reuse its five-minute (or refresh) cache entry.
        let key = format!(
            "{diff}:{url}:{}:{}",
            head.unwrap_or_default(),
            base.unwrap_or_default()
        );
        let revisions = head
            .zip(base)
            .map(|(head, base)| (head.to_owned(), base.to_owned()));
        let share_summary = head.is_none();
        self.cached_pr_request(key, refresh, async move {
            if diff && let Some((head, base)) = revisions {
                return github.fetch_revision_diff(&url, &head, &base).await;
            }
            github.fetch_detail(&url, diff, share_summary).await
        })
        .await
    }

    /// Explicit user action only: merge, toggle auto-merge, or change the
    /// pull request's status. GitHub's own reason for refusing (a disallowed
    /// merge method, a blocked merge) comes back as `Ok(Some(reason))`; never
    /// retried after an ambiguous failure.
    pub async fn update_pull_request(
        &self,
        url: &str,
        update: zuse_protocol::ChangeRequestUpdate,
    ) -> Result<Option<String>, ChangeRequestError> {
        self.update_pull_request_at_head(url, update, None).await
    }

    pub async fn update_pull_request_at_head(
        &self,
        url: &str,
        update: zuse_protocol::ChangeRequestUpdate,
        head: Option<&str>,
    ) -> Result<Option<String>, ChangeRequestError> {
        use zuse_protocol::{ChangeRequestMergeMethod as Method, ChangeRequestUpdate as Update};
        let url = validated_pull_request_url(url)?;
        if head.is_some_and(|head| !zuse_protocol::change_request_assessment::valid_head_oid(head))
        {
            return Err(ChangeRequestError::Decode);
        }
        let method_flag = |method: Method| match method {
            Method::Squash => "--squash",
            Method::Merge => "--merge",
            Method::Rebase => "--rebase",
        };
        let mut stdin = None;
        let mut args: Vec<String> = match &update {
            Update::Merge { method } => {
                vec!["merge".into(), url.clone(), method_flag(*method).into()]
            }
            Update::EnableAutoMerge { method } => vec![
                "merge".into(),
                url.clone(),
                "--auto".into(),
                method_flag(*method).into(),
            ],
            Update::DisableAutoMerge => vec!["merge".into(), url.clone(), "--disable-auto".into()],
            Update::MarkReady => vec!["ready".into(), url.clone()],
            Update::MarkDraft => vec!["ready".into(), url.clone(), "--undo".into()],
            Update::Close => vec!["close".into(), url.clone()],
            Update::Reopen => vec!["reopen".into(), url.clone()],
            Update::Edit { title, body } => {
                if title.trim().is_empty() || title.len() > 1024 || body.len() > 60000 {
                    return Err(ChangeRequestError::Decode);
                }
                stdin = Some(body.as_bytes().to_vec());
                vec![
                    "edit".into(),
                    url.clone(),
                    "--title".into(),
                    title.clone(),
                    "--body-file".into(),
                    "-".into(),
                ]
            }
            Update::AddReviewers { reviewers } => {
                if reviewers.is_empty()
                    || reviewers.len() > 15
                    || reviewers.iter().any(|reviewer| {
                        reviewer.is_empty()
                            || reviewer.starts_with('-')
                            || reviewer.len() > 100
                            || !reviewer.chars().all(|ch| {
                                ch.is_ascii_alphanumeric() || ch == '-' || ch == '/' || ch == '_'
                            })
                    })
                {
                    return Err(ChangeRequestError::Decode);
                }
                vec![
                    "edit".into(),
                    url.clone(),
                    "--add-reviewer".into(),
                    reviewers.join(","),
                ]
            }
        };
        if matches!(
            update,
            Update::Merge { .. } | Update::EnableAutoMerge { .. }
        ) && let Some(head) = head
        {
            args.extend(["--match-head-commit".into(), head.into()]);
        }
        let output = self
            .runner
            .run(ProcessRequest {
                args: std::iter::once("pr".to_owned()).chain(args).collect(),
                stdin,
                ..github_request()
            })
            .await;
        let stacked = match (&update, &output) {
            (Update::Merge { method } | Update::EnableAutoMerge { method }, Ok(output))
                if !output.success && stack_merge::needs_stack_merge(&output.stderr) =>
            {
                Some(self.merge_stacked(&url, *method, head).await)
            }
            _ => None,
        };
        // Like a comment: the write may have landed even when the receipt is
        // lost, so every cached read of this pull request is stale now.
        self.retire_pull_request(&url).await;
        if let Some(stacked) = stacked {
            return stacked;
        }
        let output = output.map_err(classify_run_error)?;
        if output.success {
            return Ok(None);
        }
        match classify_github_failure(&output.stderr) {
            ChangeRequestError::CommandFailed => Ok(Some(github_refusal(&output.stderr))),
            error => Err(error),
        }
    }

    /// Explicit user submission only. Never retry a write after an ambiguous failure.
    /// Returns the address of the new issue, always in Zuse's own repository.
    pub async fn report_bug(&self, title: &str, body: &str) -> Result<String, ChangeRequestError> {
        let client = self
            .direct_http()
            .ok_or(ChangeRequestError::CliUnavailable)?;
        let reply = client
            .rest_write_json(
                reqwest::Method::POST,
                "repos/opcodehq/zuse/issues",
                &serde_json::json!({ "title": title, "body": body, "labels": ["bug"] }),
                true,
            )
            .await?;
        serde_json::from_str::<serde_json::Value>(&reply.body)
            .ok()
            .and_then(|issue| Some(issue["html_url"].as_str()?.to_owned()))
            .filter(|url| url.starts_with("https://github.com/opcodehq/zuse/issues/"))
            .ok_or(ChangeRequestError::Decode)
    }

    /// Explicit user submission only. Never retry a write after an ambiguous failure.
    pub async fn post_comment(
        &self,
        url: &str,
        body: &str,
    ) -> Result<zuse_protocol::ChangeRequestComment, ChangeRequestError> {
        let url = validated_pull_request_url(url)?;
        if body.trim().is_empty() || body.len() > 60_000 {
            return Err(ChangeRequestError::Decode);
        }
        let parsed = reqwest::Url::parse(&url).map_err(|_| ChangeRequestError::Decode)?;
        let parts: Vec<_> = parsed.path().trim_matches('/').split('/').collect();
        let endpoint = format!(
            "repos/{}/{}/issues/{}/comments",
            parts[0], parts[1], parts[3]
        );
        let direct_value = if let Some(client) = self.direct_http() {
            let resp = client
                .rest_write_json(
                    reqwest::Method::POST,
                    &endpoint,
                    &serde_json::json!({ "body": body }),
                    true,
                )
                .await;
            self.retire_pull_request(&url).await;
            let resp = resp?;
            Some(
                serde_json::from_str::<serde_json::Value>(&resp.body)
                    .map_err(|_| ChangeRequestError::Decode)?,
            )
        } else {
            None
        };
        let value = if let Some(value) = direct_value {
            value
        } else {
            let output = self
                .runner
                .run(ProcessRequest {
                    // The body travels on stdin: a long comment would not fit a
                    // Windows command line.
                    args: vec![
                        "api".into(),
                        "--method".into(),
                        "POST".into(),
                        endpoint,
                        "--input".into(),
                        "-".into(),
                    ],
                    stdin: Some(
                        serde_json::to_vec(&serde_json::json!({ "body": body }))
                            .map_err(|_| ChangeRequestError::Decode)?,
                    ),
                    ..github_request()
                })
                .await;
            // A lost receipt may still represent an accepted write. Evict on every
            // attempt, including timeouts, and retire reads that predate it.
            self.retire_pull_request(&url).await;
            let output = output.map_err(classify_run_error)?;
            if !output.success {
                return Err(classify_github_failure(&output.stderr));
            }
            if output.stdout_truncated {
                return Err(ChangeRequestError::Decode);
            }
            serde_json::from_slice(&output.stdout).map_err(|_| ChangeRequestError::Decode)?
        };
        Ok(zuse_protocol::ChangeRequestComment {
            id: value["node_id"].as_str().unwrap_or_default().into(),
            url: value["html_url"].as_str().unwrap_or_default().into(),
            viewer_did_author: true,
            body: value["body"]
                .as_str()
                .ok_or(ChangeRequestError::Decode)?
                .into(),
            author: zuse_protocol::ChangeRequestActor {
                login: value["user"]["login"].as_str().unwrap_or_default().into(),
                avatar_url: value["user"]["avatar_url"].as_str().map(str::to_owned),
                ..Default::default()
            },
            created_at: value["created_at"].as_str().unwrap_or_default().into(),
            ..Default::default()
        })
    }

    async fn fetch_revision_diff(&self, url: &str, head: &str, base: &str) -> PrResult {
        let _slot = self
            .read_slots
            .acquire()
            .await
            .map_err(|_| ChangeRequestError::CommandFailed)?;
        let parsed = reqwest::Url::parse(url).map_err(|_| ChangeRequestError::Decode)?;
        let parts: Vec<_> = parsed.path().trim_matches('/').split('/').collect();
        let output = self
            .runner
            .run(ProcessRequest {
                args: vec![
                    "api".into(),
                    format!("repos/{}/{}/compare/{base}...{head}", parts[0], parts[1]),
                    "-H".into(),
                    "Accept: application/vnd.github.diff".into(),
                ],
                ..github_request()
            })
            .await
            .map_err(classify_run_error)?;
        if !output.success {
            return Err(classify_github_failure(&output.stderr));
        }
        if output.stdout_truncated {
            return Err(ChangeRequestError::Decode);
        }
        Ok(serde_json::Value::String(
            String::from_utf8_lossy(&output.stdout).into_owned(),
        ))
    }

    /// Fetch one PR without requiring a local checkout or executing shell text.
    async fn fetch_detail(
        &self,
        url: &str,
        diff: bool,
        share_summary: bool,
    ) -> Result<serde_json::Value, ChangeRequestError> {
        let url = validated_pull_request_url(url)?;
        if !diff {
            let value = if share_summary {
                self.summary_request(&url, true).await?
            } else {
                self.fetch_summary_data(&url, false, true).await?
            };
            let mut detail: zuse_protocol::ChangeRequestDetail =
                serde_json::from_value(value).map_err(|_| ChangeRequestError::Decode)?;
            detail.review_threads = self.fetch_review_threads(&url).await.ok();
            return serde_json::to_value(detail).map_err(|_| ChangeRequestError::Decode);
        }
        self.fetch_summary_data(&url, diff, true).await
    }

    async fn cached_repo_metadata(
        &self,
        client: &crate::github_http::GitHubHttpClient,
        owner: &str,
        repo: &str,
    ) -> Option<crate::github_graphql::RepoMetadata> {
        let key = format!(
            "{}/{}",
            owner.to_ascii_lowercase(),
            repo.to_ascii_lowercase()
        );
        {
            let cache = self.repo_metadata_cache.lock().await;
            if let Some((at, meta)) = cache.get(&key)
                && at.elapsed() < crate::github_graphql::REPO_METADATA_TTL
            {
                return Some(meta.clone());
            }
        }
        let response = client
            .graphql(
                crate::github_graphql::REPO_METADATA_QUERY,
                serde_json::json!({ "owner": owner, "name": repo }),
                false,
            )
            .await
            .ok()?;
        let meta = crate::github_graphql::parse_repo_metadata(&response);
        self.repo_metadata_cache
            .lock()
            .await
            .insert(key, (Instant::now(), meta.clone()));
        Some(meta)
    }

    async fn fetch_summary_data(&self, url: &str, diff: bool, interactive: bool) -> PrResult {
        let _slot = self
            .read_slots
            .acquire()
            .await
            .map_err(|_| ChangeRequestError::CommandFailed)?;
        let url = validated_pull_request_url(url)?;

        // Fast path: direct HTTP transport (1 GraphQL call + 5-min cached repo metadata,
        // or conditional ETag REST diff) instead of spawning two `gh` subprocesses.
        if let Some(client) = self.direct_http()
            && let Some((owner, repo, number)) = parse_pr_url_parts(&url)
        {
            if diff {
                let resp = client
                    .rest_get_conditional(
                        &format!("repos/{owner}/{repo}/pulls/{number}"),
                        "application/vnd.github.diff",
                        interactive,
                    )
                    .await?;
                return Ok(serde_json::Value::String(resp.body));
            }
            let response = client
                .graphql(
                    crate::github_graphql::PR_DETAIL_QUERY,
                    serde_json::json!({
                        "owner": owner,
                        "name": repo,
                        "number": number,
                    }),
                    interactive,
                )
                .await?;
            let (mut detail, _, _) = crate::github_graphql::parse_pr_detail(&response)?;
            if let Some(meta) = self.cached_repo_metadata(client, &owner, &repo).await {
                if detail.viewer_login.is_none() {
                    detail.viewer_login = meta.viewer_login;
                }
                detail.mentionable = meta.mentionable;
                let mut open = meta.open_prs;
                let same_repository = detail.head_repository.as_ref().is_none_or(|head| {
                    url.to_ascii_lowercase().contains(&format!(
                        "github.com/{}/",
                        head.name_with_owner.to_ascii_lowercase()
                    ))
                });
                if detail.state.eq_ignore_ascii_case("open")
                    && same_repository
                    && !open.iter().any(|pr| pr.number == detail.number)
                {
                    open.push(zuse_protocol::ChangeRequestStackEntry {
                        number: detail.number,
                        title: detail.title.clone(),
                        url: detail.url.clone(),
                        head_ref_name: detail.head_ref_name.clone(),
                        base_ref_name: detail.base_ref_name.clone(),
                        is_draft: detail.is_draft,
                    });
                }
                detail.stack = pull_request_stack(detail.number, &open);
                detail.stack_partial = stack_partial(
                    &detail.stack,
                    meta.more_open,
                    meta.default_branch.as_deref(),
                );
            }
            return serde_json::to_value(detail).map_err(|_| ChangeRequestError::Decode);
        }

        let mut args = vec![
            "pr".into(),
            if diff { "diff".into() } else { "view".into() },
            url.clone(),
        ];
        if diff {
            args.push("--color=never".into());
        } else {
            args.extend(["--json".into(), "title,body,url,number,author,baseRefName,headRefName,headRefOid,state,isDraft,reviewDecision,mergeable,additions,deletions,comments,reviews,files,statusCheckRollup,autoMergeRequest,headRepository,commits".into()]);
        }
        let output = self
            .runner
            .run(ProcessRequest {
                args,
                ..github_request()
            })
            .await
            .map_err(classify_run_error)?;
        if !output.success {
            return Err(classify_github_failure(&output.stderr));
        }
        if output.stdout_truncated {
            return Err(ChangeRequestError::Decode);
        }
        if diff {
            Ok(serde_json::Value::String(
                String::from_utf8_lossy(&output.stdout).into_owned(),
            ))
        } else {
            let mut value: serde_json::Value =
                serde_json::from_slice(&output.stdout).map_err(|_| ChangeRequestError::Decode)?;
            // GitHub uses null for absent check/review data; the wire model uses defaults.
            let checks_reported = value.get("statusCheckRollup").is_some();
            remove_nulls(&mut value);
            let mut detail: zuse_protocol::ChangeRequestDetail =
                serde_json::from_value(value).map_err(|_| ChangeRequestError::Decode)?;
            if checks_reported {
                detail.ci = zuse_protocol::change_request_assessment::ChangeRequestCi::from_checks(
                    &detail.status_check_rollup,
                );
            }
            if zuse_protocol::change_request_assessment::valid_head_oid(&detail.head_ref_oid)
                && let Ok(mut metadata) = self.fetch_pr_metadata(&detail.url, &url).await
            {
                // Who "you" are, so every comment of yours reads as yours,
                // reviews included, before you've commented here.
                detail.viewer_login = metadata.viewer_login.clone();
                detail.mentionable = std::mem::take(&mut metadata.mentionable);
                let mut open = std::mem::take(&mut metadata.open);
                // An open pull request older than the page read still finds
                // its stack, unless it comes from a fork.
                let same_repository = detail.head_repository.as_ref().is_none_or(|head| {
                    url.to_ascii_lowercase().contains(&format!(
                        "github.com/{}/",
                        head.name_with_owner.to_ascii_lowercase()
                    ))
                });
                if detail.state.eq_ignore_ascii_case("open")
                    && same_repository
                    && !open.iter().any(|pr| pr.number == detail.number)
                {
                    open.push(zuse_protocol::ChangeRequestStackEntry {
                        number: detail.number,
                        title: detail.title.clone(),
                        url: detail.url.clone(),
                        head_ref_name: detail.head_ref_name.clone(),
                        base_ref_name: detail.base_ref_name.clone(),
                        is_draft: detail.is_draft,
                    });
                }
                detail.stack = pull_request_stack(detail.number, &open);
                detail.stack_partial = stack_partial(
                    &detail.stack,
                    metadata.more_open,
                    metadata.default_branch.as_deref(),
                );
                let avatars = metadata.avatars();
                let bots = metadata.bots();
                for actor in std::iter::once(&mut detail.author)
                    .chain(
                        detail
                            .comments
                            .iter_mut()
                            .map(|comment| &mut comment.author),
                    )
                    .chain(detail.reviews.iter_mut().map(|review| &mut review.author))
                {
                    if let Some(url) = avatars.get(&actor.login) {
                        actor.avatar_url = Some(url.clone());
                    }
                    actor.bot = bots.contains(&actor.login);
                }
                let checks = metadata.checks();
                let base = metadata.base_ref_oid.clone();
                if metadata.head_ref_oid.as_deref() == Some(detail.head_ref_oid.as_str())
                    && let Some(commits) = detail.commits.as_mut()
                {
                    for commit in commits {
                        if let Some(stats) = metadata
                            .commits
                            .as_ref()
                            .and_then(|value| value["nodes"].as_array())
                            .and_then(|nodes| {
                                nodes.iter().map(|node| &node["commit"]).find(|stats| {
                                    stats["oid"].as_str() == Some(commit.oid.as_str())
                                })
                            })
                        {
                            commit.additions = stats["additions"].as_u64();
                            commit.deletions = stats["deletions"].as_u64();
                        }
                    }
                }
                let (head, ci, authored, requested) = metadata.into_fields();
                if head == detail.head_ref_oid {
                    if let Some(base) = base.filter(|base| {
                        zuse_protocol::change_request_assessment::valid_head_oid(base)
                    }) {
                        detail.base_ref_oid = base;
                    }
                    if let Some(checks) = checks {
                        detail.status_check_rollup = checks;
                    } else if ci.state != detail.ci.state {
                        detail.status_check_rollup.clear();
                    }
                    detail.ci = ci;
                    detail.viewer_did_author = authored;
                    detail.viewer_review_requested = requested;
                } else {
                    // Detail/check names belong to an older head: do not attest
                    // to them after the branch moved during the two reads.
                    detail.ci = Default::default();
                    detail.status_check_rollup.clear();
                }
            }
            serde_json::to_value(detail).map_err(|_| ChangeRequestError::Decode)
        }
    }

    async fn fetch_pr_metadata(
        &self,
        canonical: &str,
        requested: &str,
    ) -> Result<GhPrMetadata, ChangeRequestError> {
        let url = validated_pull_request_url(if canonical.is_empty() {
            requested
        } else {
            canonical
        })?;
        let parts: Vec<_> = url.split('/').collect();
        let output = self
            .runner
            .run(ProcessRequest {
                args: vec![
                    "api".into(),
                    "graphql".into(),
                    "-f".into(),
                    format!("query={GITHUB_PR_METADATA_QUERY}"),
                    "-f".into(),
                    format!("owner={}", parts[3]),
                    "-f".into(),
                    format!("name={}", parts[4]),
                    "-F".into(),
                    format!("number={}", parts[6]),
                ],
                ..github_request()
            })
            .await
            .map_err(classify_run_error)?;
        if !output.success {
            return Err(classify_github_failure(&output.stderr));
        }
        if output.stdout_truncated {
            return Err(ChangeRequestError::Decode);
        }
        let value: serde_json::Value =
            serde_json::from_slice(&output.stdout).map_err(|_| ChangeRequestError::Decode)?;
        if value["errors"]
            .as_array()
            .is_some_and(|errors| !errors.is_empty())
        {
            return Err(ChangeRequestError::Decode);
        }
        let mut metadata: GhPrMetadata =
            serde_json::from_value(value["data"]["repository"]["pullRequest"].clone())
                .map_err(|_| ChangeRequestError::Decode)?;
        metadata.viewer_login = value["data"]["viewer"]["login"]
            .as_str()
            .filter(|login| !login.is_empty())
            .map(str::to_owned);
        metadata.mentionable = mentionable_people(&value["data"]["repository"]["assignableUsers"]);
        metadata.open = open_pull_requests(&value["data"]["repository"]["pullRequests"]);
        metadata.more_open = value["data"]["repository"]["pullRequests"]["pageInfo"]["hasNextPage"]
            .as_bool()
            .unwrap_or(false);
        metadata.default_branch = value["data"]["repository"]["defaultBranchRef"]["name"]
            .as_str()
            .map(str::to_owned);
        Ok(metadata)
    }

    /// GitHub's current `owner/name` for `repository`, following renames.
    /// `None` when GitHub can't resolve it (missing, private to another
    /// account, offline). Shares the board's cache and rate-limit pause.
    pub async fn canonical_repository(&self, repository: &str) -> Option<String> {
        if !valid_pr_repository(repository) {
            return None;
        }
        let repository = repository.to_ascii_lowercase();
        let key = format!("repository:{repository}");
        let github = self.clone();
        let lookup = self.cached_pr_request(key, false, async move {
            let (owner, name) = repository
                .split_once('/')
                .ok_or(ChangeRequestError::UnsupportedRepository)?;
            let output = github
                .runner
                .run(ProcessRequest {
                    args: vec![
                        "api".into(),
                        "graphql".into(),
                        "-f".into(),
                        format!("query={GITHUB_REPOSITORY_QUERY}"),
                        "-f".into(),
                        format!("owner={owner}"),
                        "-f".into(),
                        format!("name={name}"),
                    ],
                    ..github_request()
                })
                .await
                .map_err(classify_run_error)?;
            if !output.success {
                return Err(classify_github_failure(&output.stderr));
            }
            if output.stdout_truncated {
                return Err(ChangeRequestError::Decode);
            }
            let value: serde_json::Value =
                serde_json::from_slice(&output.stdout).map_err(|_| ChangeRequestError::Decode)?;
            Ok(value["data"]["repository"]["nameWithOwner"].clone())
        });
        let value = tokio::time::timeout(Duration::from_secs(5), lookup)
            .await
            .ok()?
            .ok()?;
        value
            .as_str()
            .filter(|canonical| valid_pr_repository(canonical))
            .map(str::to_owned)
    }

    pub fn new() -> Self {
        let mut cli = Self::with_runner(Arc::new(SystemProcessRunner));
        cli.http = Some(crate::github_http::GitHubHttpClient::new(None));
        cli
    }

    fn with_runner(runner: Arc<dyn ProcessRunner>) -> Self {
        Self {
            runner,
            managed_launcher: None,
            http: None,
            repo_metadata_cache: Default::default(),
            pr_cache: Default::default(),
            store: None,
            account: Default::default(),
            account_scope: Default::default(),
            refresh: Default::default(),
            read_slots: Arc::new(tokio::sync::Semaphore::new(4)),
        }
    }

    /// Configure the local GitHub App session directory without opening the PR board store.
    pub(crate) fn with_app_session_dir(mut self, data_dir: &Path) -> Self {
        if self.http.is_some() {
            self.http = Some(crate::github_http::GitHubHttpClient::new(Some(data_dir)));
        }
        self
    }

    /// Keep the board's first pages in `data_dir`, so it opens at once.
    pub(crate) fn with_store(mut self, data_dir: &Path) -> Self {
        self.store = Some(crate::change_request_store::ChangeRequestStore::new(
            data_dir,
        ));
        if self.http.is_some()
            && !self
                .http
                .as_ref()
                .is_some_and(|c| c.credentials().app_sign_in().has_session_path())
        {
            self.http = Some(crate::github_http::GitHubHttpClient::new(Some(data_dir)));
        }
        self
    }

    /// The active github.com account, read from `gh`'s local config (no
    /// network). Re-read every 30 seconds so `gh auth switch` takes effect.
    /// `None` when it can't be told — including a token in the environment,
    /// which may belong to another account — and then nothing is stored.
    async fn store_account(&self) -> Option<String> {
        if self
            .managed_launcher
            .as_ref()
            .is_some_and(|slot| slot.is_required())
        {
            return None;
        }

        if ["GH_TOKEN", "GITHUB_TOKEN"]
            .iter()
            .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
        {
            return None;
        }
        let scope = self.credential_scope().await;
        let mut previous_scope = self.account_scope.lock().await;
        let mut account = self.account.lock().await;
        if *previous_scope != scope {
            *account = None;
            *previous_scope = scope;
        }
        drop(previous_scope);
        if let Some((read_at, login)) = account.as_ref()
            && read_at.elapsed() < Duration::from_secs(30)
        {
            return login.clone();
        }
        let login = self
            .runner
            .run(ProcessRequest {
                args: vec![
                    "config".into(),
                    "get".into(),
                    "user".into(),
                    "-h".into(),
                    "github.com".into(),
                ],
                timeout: Duration::from_secs(5),
                ..github_request()
            })
            .await
            .ok()
            .filter(|output| output.success && !output.stdout_truncated)
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .map(|login| login.trim().to_owned())
            .filter(|login| {
                !login.is_empty()
                    && login.len() <= 39
                    && login
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            });
        *account = Some((Instant::now(), login.clone()));
        login
    }

    /// One page of open pull requests, 50 at a time, newest updates first.
    ///
    /// `cached` asks for the first page's on-disk copy, whatever its age, so
    /// the board can show it at once and refresh behind it; without one it
    /// reads GitHub as usual. Every first page read from GitHub is stored.
    pub async fn list_page(
        &self,
        repository: &str,
        filter: zuse_protocol::ChangeRequestFilter,
        after: Option<&str>,
        refresh: bool,
        cached: bool,
    ) -> Result<zuse_protocol::ChangeRequestPage, ChangeRequestError> {
        if !valid_pr_repository(repository) {
            return Err(ChangeRequestError::UnsupportedRepository);
        }
        if after.is_some_and(|cursor| !valid_page_cursor(cursor)) {
            return Err(ChangeRequestError::Decode);
        }
        let first_page = after.is_none();
        let stored = match &self.store {
            Some(store) if first_page => self
                .store_account()
                .await
                .map(|account| (store.clone(), account)),
            _ => None,
        };
        if cached
            && !refresh
            && let Some((store, account)) = &stored
            && let Some(page) = store.load(account, repository, filter).await
        {
            return Ok(page);
        }
        let page = self
            .fetch_list_page(repository, filter, after, refresh)
            .await?;
        if let Some((store, account)) = stored {
            store.save(&account, repository, filter, &page).await;
        }
        Ok(page)
    }

    async fn fetch_list_page(
        &self,
        repository: &str,
        filter: zuse_protocol::ChangeRequestFilter,
        after: Option<&str>,
        refresh: bool,
    ) -> Result<zuse_protocol::ChangeRequestPage, ChangeRequestError> {
        let repository = repository.to_ascii_lowercase();
        let key = format!("list:{repository}:{filter:?}:{}", after.unwrap_or_default());
        let github = self.clone();
        let after = after.map(str::to_owned);
        let result = self
            .cached_pr_request(key, refresh, async move {
                let page = github
                    .fetch_filtered_page(&repository, filter, after.as_deref())
                    .await?;
                serde_json::to_value(page).map_err(|_| ChangeRequestError::Decode)
            })
            .await?;
        serde_json::from_value(result).map_err(|_| ChangeRequestError::Decode)
    }

    async fn fetch_filtered_page(
        &self,
        repository: &str,
        filter: zuse_protocol::ChangeRequestFilter,
        after: Option<&str>,
    ) -> Result<zuse_protocol::ChangeRequestPage, ChangeRequestError> {
        let (page, canonical) = self.fetch_scoped_search(repository, filter, after).await?;
        if after.is_none()
            && page.items.is_empty()
            && let Some(canonical) = canonical
            && !canonical.eq_ignore_ascii_case(repository)
        {
            // Search does not follow repository renames, although repository()
            // does. Follow only that verified canonical name, at most once.
            // Clients adopt the canonical name, so later pages query it directly.
            return self
                .fetch_scoped_search(&canonical, filter, None)
                .await
                .map(|result| result.0);
        }
        Ok(page)
    }

    async fn fetch_scoped_search(
        &self,
        repository: &str,
        filter: zuse_protocol::ChangeRequestFilter,
        after: Option<&str>,
    ) -> Result<(zuse_protocol::ChangeRequestPage, Option<String>), ChangeRequestError> {
        let _slot = self
            .read_slots
            .acquire()
            .await
            .map_err(|_| ChangeRequestError::CommandFailed)?;
        let (owner, name) = repository
            .split_once('/')
            .ok_or(ChangeRequestError::UnsupportedRepository)?;
        let qualifier = match filter {
            zuse_protocol::ChangeRequestFilter::All => "is:open ",
            zuse_protocol::ChangeRequestFilter::Authored => "is:open author:@me ",
            zuse_protocol::ChangeRequestFilter::Reviewing => "is:open review-requested:@me ",
            zuse_protocol::ChangeRequestFilter::Merged => "is:merged ",
            zuse_protocol::ChangeRequestFilter::AllStates => "",
        };
        let response = if let Some(client) = self.direct_http() {
            let mut vars = serde_json::json!({
                "owner": owner,
                "name": name,
                "search": format!("is:pr {qualifier}repo:{repository} sort:updated-desc"),
            });
            if let Some(cursor) = after {
                vars["after"] = serde_json::Value::String(cursor.to_owned());
            }
            let raw = client.graphql(GITHUB_SEARCH_QUERY, vars, true).await?;
            serde_json::from_value::<GhSearchResponse>(raw)
                .map_err(|_| ChangeRequestError::Decode)?
        } else {
            let request = ProcessRequest {
                args: vec![
                    "api".into(),
                    "graphql".into(),
                    "-f".into(),
                    format!("query={GITHUB_SEARCH_QUERY}"),
                    "-f".into(),
                    format!("owner={owner}"),
                    "-f".into(),
                    format!("name={name}"),
                    "-f".into(),
                    format!("search=is:pr {qualifier}repo:{repository} sort:updated-desc"),
                ]
                .into_iter()
                .chain(
                    after
                        .into_iter()
                        .flat_map(|cursor| ["-f".into(), format!("after={cursor}")]),
                )
                .collect(),
                stdin: None,
                ..github_request()
            };
            let output = self.runner.run(request).await.map_err(classify_run_error)?;
            let parsed = (!output.stdout_truncated)
                .then(|| serde_json::from_slice::<GhSearchResponse>(&output.stdout).ok())
                .flatten();
            // `gh` exits non-zero whenever the response carries `errors`, including
            // the one that accompanies results the viewer cannot read. Those pages
            // are still usable once the repository itself resolved.
            match parsed {
                Some(response) if output.success || response.data.repository.is_some() => response,
                _ if !output.success => return Err(classify_github_failure(&output.stderr)),
                _ => return Err(ChangeRequestError::Decode),
            }
        };
        let partial_metadata = !response.errors.is_empty();
        let canonical = response.data.repository.map(|repo| repo.name_with_owner);
        if canonical
            .as_deref()
            .is_some_and(|repo| !valid_pr_repository(repo))
        {
            return Err(ChangeRequestError::Decode);
        }
        let mut items = response
            .data
            .search
            .nodes
            .into_iter()
            .flatten()
            .map(to_list_item)
            .collect::<Result<Vec<_>, _>>()?;
        for item in &mut items {
            if partial_metadata {
                item.ci = Default::default();
                item.viewer_did_author = None;
                item.viewer_review_requested = None;
            }
            if filter == zuse_protocol::ChangeRequestFilter::Authored {
                item.viewer_did_author = Some(true);
            }
            if filter == zuse_protocol::ChangeRequestFilter::Reviewing {
                item.viewer_review_requested = Some(true);
            }
        }
        // GitHub can return the canonical name of a renamed repository.
        // Scope is enforced by the query, not by matching an old remote name.
        items.truncate(50);
        items.sort_by(|left, right| {
            right
                .updated_at
                .cmp(&left.updated_at)
                .then_with(|| left.repository.cmp(&right.repository))
                .then_with(|| left.number.cmp(&right.number))
        });
        let info = response.data.search.page_info;
        let next_cursor = info
            .filter(|info| info.has_next_page && !items.is_empty())
            .and_then(|info| info.end_cursor)
            .filter(|cursor| valid_page_cursor(cursor));
        Ok((
            zuse_protocol::ChangeRequestPage {
                items,
                next_cursor,
                total_count: response.data.search.issue_count,
                fetched_at: Some(Utc::now()),
            },
            canonical,
        ))
    }

    async fn list_for_selector(
        &self,
        source: &CheckoutSourceContext,
        selector: &str,
    ) -> Result<Vec<GhPullRequest>, ChangeRequestError> {
        let _slot = self
            .read_slots
            .acquire()
            .await
            .map_err(|_| ChangeRequestError::CommandFailed)?;
        let request = ProcessRequest {
            program: "gh".into(),
            args: vec![
                "pr".into(),
                "list".into(),
                "--head".into(),
                selector.into(),
                "--state".into(),
                "all".into(),
                "--limit".into(),
                GITHUB_RESULT_LIMIT.into(),
                "--json".into(),
                GITHUB_JSON_FIELDS.into(),
            ],
            stdin: None,
            cwd: Some(source.checkout_root.clone()),
            env: vec![("GH_PROMPT_DISABLED".into(), "1".into())],
            timeout: GITHUB_TIMEOUT,
            output_limit: GITHUB_OUTPUT_LIMIT,
        };
        let output = self.runner.run(request).await.map_err(classify_run_error)?;
        if !output.success {
            return Err(classify_github_failure(&output.stderr));
        }
        if output.stdout_truncated {
            return Err(ChangeRequestError::Decode);
        }
        serde_json::from_slice(&output.stdout).map_err(|_| ChangeRequestError::Decode)
    }

    /// Resolve the remote's default branch through the provider API.
    ///
    /// This deliberately never uses Git remote transport (`git ls-remote`)
    /// against the watched checkout, which would honor repository-controlled
    /// transport and credential configuration. `gh` queries the
    /// already-sanitized host/owner/repository identity with its own
    /// credentials. Failures degrade to "unknown", matching the pre-existing
    /// behavior when a default branch cannot be determined.
    async fn default_branch(&self, source: &CheckoutSourceContext) -> Option<String> {
        let host = source.branch.host.as_deref()?;
        let owner = source.branch.owner.as_deref()?;
        let repository = source.branch.repository.as_deref()?;
        let request = ProcessRequest {
            program: "gh".into(),
            args: vec![
                "repo".into(),
                "view".into(),
                format!("{host}/{owner}/{repository}"),
                "--json".into(),
                "defaultBranchRef".into(),
            ],
            stdin: None,
            cwd: Some(source.checkout_root.clone()),
            env: vec![("GH_PROMPT_DISABLED".into(), "1".into())],
            timeout: GITHUB_TIMEOUT,
            output_limit: GITHUB_OUTPUT_LIMIT,
        };
        let output = self.runner.run(request).await.ok()?;
        if !output.success || output.stdout_truncated {
            return None;
        }
        let view: GhRepoView = serde_json::from_slice(&output.stdout).ok()?;
        view.default_branch_ref
            .map(|reference| reference.name)
            .filter(|name| !name.is_empty())
    }
}

/// Board requests run against GitHub.com without a checkout or interactive prompts.
fn github_request() -> ProcessRequest {
    ProcessRequest {
        program: "gh".into(),
        args: Vec::new(),
        stdin: None,
        cwd: None,
        env: vec![
            ("GH_PROMPT_DISABLED".into(), "1".into()),
            ("GH_HOST".into(), "github.com".into()),
        ],
        timeout: GITHUB_TIMEOUT,
        output_limit: GITHUB_OUTPUT_LIMIT,
    }
}

impl Default for GitHubCli {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl ChangeRequestProvider for GitHubCli {
    fn provider(&self) -> &'static str {
        "github"
    }

    async fn find_for_branch(
        &self,
        source: &CheckoutSourceContext,
    ) -> Result<Option<ChangeRequestSummary>, ChangeRequestError> {
        if source.branch.host.is_none()
            || source.branch.owner.is_none()
            || source.branch.repository.is_none()
        {
            return Err(ChangeRequestError::UnsupportedRepository);
        }
        if source.branch.head_selectors.is_empty() {
            return Ok(None);
        }

        // `gh pr list --head` accepts a branch, not owner:branch. Source
        // ownership is checked on the returned candidates below.
        let candidates = self
            .list_for_selector(source, &source.branch.head_branch)
            .await?;
        if candidates.is_empty() {
            return Ok(None);
        }
        let default_branch = match source.default_branch.clone() {
            Some(branch) => Some(branch),
            None if needs_default_branch(source, &candidates) => self.default_branch(source).await,
            None => None,
        };
        select_pull_request(
            self.provider(),
            source,
            default_branch.as_deref(),
            candidates,
        )
    }
}

impl BranchHeadContext {
    /// Build provider head selectors from already-inspected Git branch metadata.
    pub fn resolve(
        local_branch: impl Into<String>,
        upstream_ref: Option<&str>,
        remote_name: Option<&str>,
        remote_url: Option<&str>,
    ) -> Self {
        let local_branch = local_branch.into();
        let upstream_ref = non_empty(upstream_ref).map(str::to_owned);
        let remote_name = non_empty(remote_name)
            .map(str::to_owned)
            .or_else(|| upstream_ref.as_deref().and_then(remote_from_upstream));
        let remote_url = non_empty(remote_url).map(str::to_owned);
        let parsed_remote = remote_url.as_deref().and_then(parse_git_remote);
        let upstream_branch = upstream_ref
            .as_deref()
            .and_then(|upstream| branch_from_upstream(upstream, remote_name.as_deref()));
        let head_branch = upstream_branch.unwrap_or(&local_branch).to_owned();

        let mut head_selectors = Vec::new();
        if let Some(remote) = parsed_remote.as_ref() {
            push_unique(
                &mut head_selectors,
                format!("{}:{head_branch}", remote.owner),
            );
        }
        if upstream_ref.is_some() {
            push_unique(&mut head_selectors, head_branch.clone());
        }
        if upstream_ref.is_none() || local_branch == head_branch {
            push_unique(&mut head_selectors, local_branch.clone());
        }

        Self {
            local_branch,
            upstream_ref,
            remote_name,
            remote_url,
            host: parsed_remote.as_ref().map(|remote| remote.host.clone()),
            repository: parsed_remote
                .as_ref()
                .map(|remote| remote.repository.clone()),
            owner: parsed_remote.map(|remote| remote.owner),
            head_branch,
            head_selectors,
        }
    }
}

/// Parse the SSH scp-like, SSH URL, and HTTP(S) forms commonly used by GitHub.
///
/// The host is intentionally not restricted to `github.com`: GitHub Enterprise
/// installations use arbitrary hostnames and are resolved later by the provider.
pub fn parse_git_remote(remote_url: &str) -> Option<GitRemote> {
    let remote_url = remote_url.trim();
    if remote_url.is_empty() || remote_url.chars().any(char::is_whitespace) {
        return None;
    }

    let (host, path) = if let Some((scheme, remainder)) = remote_url.split_once("://") {
        if !matches!(
            scheme.to_ascii_lowercase().as_str(),
            "ssh" | "http" | "https"
        ) {
            return None;
        }
        let (authority, path) = remainder.split_once('/')?;
        (host_from_authority(authority)?, path)
    } else {
        let (authority, path) = remote_url.split_once(':')?;
        if authority.contains('/') || path.starts_with('/') {
            return None;
        }
        (host_from_authority(authority)?, path)
    };

    let path = path.trim_matches('/');
    let mut segments = path.split('/');
    let owner = segments.next()?;
    let repository = segments.next()?;
    if segments.next().is_some() || owner.is_empty() || repository.is_empty() {
        return None;
    }
    let repository = repository.strip_suffix(".git").unwrap_or(repository);
    if repository.is_empty() {
        return None;
    }

    Some(GitRemote {
        host: host.to_ascii_lowercase(),
        owner: owner.to_owned(),
        repository: repository.to_owned(),
    })
}

/// The scp-like (`git@host:owner/repo`) and `ssh://` forms, whose host may
/// be an `~/.ssh/config` alias. HTTP(S) hosts are always literal.
fn is_ssh_remote(remote_url: &str) -> bool {
    match remote_url.trim().split_once("://") {
        Some((scheme, _)) => scheme.eq_ignore_ascii_case("ssh"),
        None => true,
    }
}

/// A host alias safe to hand to `ssh -G` as its destination argument: never
/// an option, a user, or a port.
fn valid_ssh_alias(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && !host.starts_with('-')
        && host
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
}

/// The `hostname` line of `ssh -G` output: the host an alias connects to.
fn ssh_config_hostname(config: &str) -> Option<&str> {
    config.lines().find_map(|line| {
        let (key, value) = line.trim().split_once(char::is_whitespace)?;
        key.eq_ignore_ascii_case("hostname").then(|| value.trim())
    })
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

fn host_from_authority(authority: &str) -> Option<&str> {
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = host.split_once(':').map_or(host, |(host, _)| host);
    (!host.is_empty()).then_some(host)
}

fn remote_from_upstream(upstream: &str) -> Option<String> {
    normalized_upstream(upstream)
        .split_once('/')
        .map(|(remote, _)| remote.to_owned())
}

fn branch_from_upstream<'a>(upstream: &'a str, remote_name: Option<&str>) -> Option<&'a str> {
    let upstream = normalized_upstream(upstream);
    if let Some(remote_name) = remote_name {
        let prefix = format!("{remote_name}/");
        if let Some(branch) = upstream.strip_prefix(&prefix) {
            return (!branch.is_empty()).then_some(branch);
        }
    }
    upstream
        .split_once('/')
        .and_then(|(_, branch)| (!branch.is_empty()).then_some(branch))
}

/// `<remote>/<branch>` from a branch's `remote` and `merge` configuration.
fn upstream_from_merge(remote: &str, merge: &str) -> Option<String> {
    let branch = merge.trim();
    let branch = branch.strip_prefix("refs/heads/").unwrap_or(branch);
    (!remote.is_empty() && !branch.is_empty()).then(|| format!("{remote}/{branch}"))
}

fn normalized_upstream(upstream: &str) -> &str {
    upstream.strip_prefix("refs/remotes/").unwrap_or(upstream)
}

fn push_unique(values: &mut Vec<String>, value: String) {
    if !values.contains(&value) {
        values.push(value);
    }
}

#[derive(Clone)]
struct GitCheckoutInspector {
    runner: Arc<dyn ProcessRunner>,
}

impl GitCheckoutInspector {
    fn new(runner: Arc<dyn ProcessRunner>) -> Self {
        Self { runner }
    }

    async fn inspect(&self, cwd: &Path) -> Result<CheckoutSourceContext, ChangeRequestError> {
        let checkout_root_value = self
            .git_required(cwd, &["rev-parse", "--show-toplevel"])
            .await?;
        if checkout_root_value.is_empty() {
            return Err(ChangeRequestError::RepositoryUnavailable);
        }
        let checkout_root = PathBuf::from(checkout_root_value);
        let local_branch = self
            .git_required(&checkout_root, &["branch", "--show-current"])
            .await?;
        if local_branch.is_empty() || local_branch == "HEAD" {
            return Err(ChangeRequestError::RepositoryUnavailable);
        }

        let mut upstream_ref = self
            .git_optional(
                &checkout_root,
                &[
                    "rev-parse",
                    "--abbrev-ref",
                    "--symbolic-full-name",
                    "@{upstream}",
                ],
            )
            .await;
        let branch_remote_key = format!("branch.{local_branch}.remote");
        let mut remote_name = self
            .git_optional(&checkout_root, &["config", "--get", &branch_remote_key])
            .await
            .filter(|remote| remote != ".");
        // `@{upstream}` fails until the tracked branch has been fetched, yet
        // the configured merge ref still names the remote branch a pull
        // request was opened from, which may differ from the local name.
        if upstream_ref.is_none()
            && let Some(remote) = remote_name.as_deref()
        {
            let merge_key = format!("branch.{local_branch}.merge");
            upstream_ref = self
                .git_optional(&checkout_root, &["config", "--get", &merge_key])
                .await
                .and_then(|merge| upstream_from_merge(remote, &merge));
        }
        if remote_name.is_none() {
            remote_name = upstream_ref.as_deref().and_then(remote_from_upstream);
        }
        if remote_name.is_none() {
            remote_name = self
                .git_optional(&checkout_root, &["config", "--get", "remote.pushDefault"])
                .await;
        }
        if remote_name.is_none()
            && let Some(remotes) = self.git_optional(&checkout_root, &["remote"]).await
        {
            let remotes: Vec<_> = remotes
                .lines()
                .filter(|remote| !remote.is_empty())
                .collect();
            // `origin` is Git's conventional default destination when no
            // branch/upstream or push-default configuration is present. It is
            // still the useful PR source for a local branch in a fork +
            // upstream checkout.
            remote_name = remotes
                .iter()
                .find(|remote| **remote == "origin")
                .map(|remote| (*remote).to_owned())
                .or_else(|| (remotes.len() == 1).then(|| remotes[0].to_owned()));
        }

        // A push URL that isn't a remote (a fork's
        // `DISABLED--push-to-your-fork-origin-instead`) falls back to the
        // fetch URL, which still identifies the repository.
        let remote_url = if let Some(remote) = remote_name.as_deref() {
            self.git_optional(&checkout_root, &["remote", "get-url", "--push", remote])
                .await
                .filter(|url| parse_git_remote(url).is_some())
        } else {
            None
        };
        let remote_url = if remote_url.is_none() {
            if let Some(remote) = remote_name.as_deref() {
                self.git_optional(&checkout_root, &["remote", "get-url", remote])
                    .await
            } else {
                None
            }
        } else {
            remote_url
        };

        let branch = BranchHeadContext::resolve(
            local_branch,
            upstream_ref.as_deref(),
            remote_name.as_deref(),
            remote_url.as_deref(),
        );
        // The default branch is read from local refs only. `refs/remotes/
        // <remote>/HEAD` is a fetch-time cache and may be absent; the provider
        // resolves the remote's default branch itself when needed. Never fall
        // back to `git ls-remote` here: it executes repository-controlled
        // transport and credential configuration (for example
        // `core.sshCommand`), which would let any watched checkout run
        // arbitrary commands on the host.
        let default_branch = if let Some(remote) = branch.remote_name.as_deref() {
            let remote_head = format!("refs/remotes/{remote}/HEAD");
            self.git_optional(
                &checkout_root,
                &["symbolic-ref", "--quiet", "--short", &remote_head],
            )
            .await
            .and_then(|reference| branch_from_upstream(&reference, Some(remote)).map(str::to_owned))
        } else {
            None
        };

        Ok(CheckoutSourceContext {
            checkout_root,
            branch,
            default_branch,
        })
    }

    async fn git_required(&self, cwd: &Path, args: &[&str]) -> Result<String, ChangeRequestError> {
        self.git(cwd, args)
            .await
            .ok_or(ChangeRequestError::RepositoryUnavailable)
    }

    async fn git_optional(&self, cwd: &Path, args: &[&str]) -> Option<String> {
        self.git(cwd, args).await
    }

    async fn git(&self, cwd: &Path, args: &[&str]) -> Option<String> {
        let output = self
            .runner
            .run(ProcessRequest {
                program: "git".into(),
                args: args.iter().map(|arg| (*arg).to_owned()).collect(),
                stdin: None,
                cwd: Some(cwd.to_owned()),
                env: Vec::new(),
                timeout: GIT_TIMEOUT,
                output_limit: GIT_OUTPUT_LIMIT,
            })
            .await
            .ok()?;
        if !output.success || output.stdout_truncated {
            return None;
        }
        String::from_utf8(output.stdout)
            .ok()
            .map(|value| value.trim().to_owned())
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhRepoView {
    default_branch_ref: Option<GhBranchRef>,
}

#[derive(Debug, Deserialize)]
struct GhBranchRef {
    name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhPullRequest {
    number: u64,
    title: String,
    url: String,
    state: GhPullRequestState,
    base_ref_name: String,
    head_ref_name: String,
    updated_at: DateTime<Utc>,
    is_cross_repository: bool,
    head_repository_owner: GhRepositoryOwner,
    #[serde(default)]
    is_draft: bool,
    /// Kept as text: `gh pr list` reports an empty string for no decision,
    /// which must not fail the whole lookup.
    #[serde(default)]
    review_decision: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhSearchPullRequest {
    #[serde(default)]
    author: Option<zuse_protocol::ChangeRequestActor>,
    #[serde(flatten)]
    metadata: GhPrMetadata,
    number: u64,
    title: String,
    url: String,
    state: GhPullRequestState,
    repository: GhSearchRepository,
    mergeable: GhMergeability,
    review_decision: Option<GhReviewDecision>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    is_draft: bool,
    additions: u64,
    deletions: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhPrMetadata {
    #[serde(default)]
    author: Option<zuse_protocol::ChangeRequestActor>,
    #[serde(default)]
    comments: Option<serde_json::Value>,
    #[serde(default)]
    reviews: Option<serde_json::Value>,
    #[serde(default)]
    commits: Option<serde_json::Value>,
    #[serde(default)]
    head_ref_oid: Option<String>,
    /// Read here rather than through `gh pr view --json`: older `gh`
    /// releases (Ubuntu's 2.45) reject `baseRefOid` as an unknown field.
    #[serde(default)]
    base_ref_oid: Option<String>,
    #[serde(default)]
    viewer_did_author: Option<bool>,
    #[serde(default)]
    viewer_latest_review_request: Option<GhReviewRequestId>,
    #[serde(default)]
    review_requests: Option<GhReviewRequests>,
    // Missing and explicit null have different meanings (unavailable vs no checks).
    #[serde(default)]
    #[serde(deserialize_with = "present_nullable")]
    status_check_rollup: Option<Option<GhCiRollup>>,
    /// The signed-in account, read beside the pull request (`viewer`).
    #[serde(skip)]
    viewer_login: Option<String>,
    /// The repository's assignable users, read beside the pull request.
    #[serde(skip)]
    mentionable: Vec<zuse_protocol::ChangeRequestPerson>,
    /// The repository's open same-repository pull requests (newest 100), for
    /// finding this one's stack.
    #[serde(skip)]
    open: Vec<zuse_protocol::ChangeRequestStackEntry>,
    /// More open pull requests exist than `open` holds.
    #[serde(skip)]
    more_open: bool,
    #[serde(skip)]
    default_branch: Option<String>,
}

/// `pullRequests` nodes from this repository (forks' branch names can
/// collide with ours, so cross-repository ones are left out).
fn open_pull_requests(
    connection: &serde_json::Value,
) -> Vec<zuse_protocol::ChangeRequestStackEntry> {
    connection["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|node| node["isCrossRepository"].as_bool() != Some(true))
        .filter_map(|node| {
            Some(zuse_protocol::ChangeRequestStackEntry {
                number: node["number"].as_u64()?,
                title: node["title"].as_str()?.to_owned(),
                url: node["url"].as_str()?.to_owned(),
                head_ref_name: node["headRefName"].as_str()?.to_owned(),
                base_ref_name: node["baseRefName"].as_str()?.to_owned(),
                is_draft: node["isDraft"].as_bool().unwrap_or(false),
            })
        })
        .collect()
}

/// Whether a stack read from a partial list may go on below its last
/// entry: only when more open pull requests exist and that entry isn't
/// based on the default branch (or the default branch is unknown).
fn stack_partial(
    stack: &[zuse_protocol::ChangeRequestStackEntry],
    more_open: bool,
    default_branch: Option<&str>,
) -> bool {
    more_open
        && stack
            .last()
            .is_some_and(|bottom| default_branch != Some(bottom.base_ref_name.as_str()))
}

/// The chain of open pull requests through `number`, top first: down
/// through the one whose head is each base, up while exactly one is based
/// on each head (a fork in the stack ends it). Fewer than two is no stack.
fn pull_request_stack(
    number: u64,
    open: &[zuse_protocol::ChangeRequestStackEntry],
) -> Vec<zuse_protocol::ChangeRequestStackEntry> {
    let Some(current) = open.iter().find(|pr| pr.number == number) else {
        return Vec::new();
    };
    let mut chain = vec![current.clone()];
    // Down to the trunk; the seen check stops a cycle.
    let mut below = current;
    while let Some(parent) = open.iter().find(|pr| {
        pr.head_ref_name == below.base_ref_name
            && !chain.iter().any(|seen| seen.number == pr.number)
    }) {
        chain.push(parent.clone());
        below = parent;
    }
    chain.reverse();
    // Up while the stack doesn't branch.
    let mut above = current;
    loop {
        let mut children = open.iter().filter(|pr| {
            pr.base_ref_name == above.head_ref_name
                && !chain.iter().any(|seen| seen.number == pr.number)
        });
        let (Some(child), None) = (children.next(), children.next()) else {
            break;
        };
        chain.push(child.clone());
        above = child;
    }
    if chain.len() < 2 {
        return Vec::new();
    }
    chain.reverse();
    chain
}

/// `assignableUsers` nodes as people to mention; nameless and blank
/// entries keep only what GitHub gave.
fn mentionable_people(connection: &serde_json::Value) -> Vec<zuse_protocol::ChangeRequestPerson> {
    let text = |value: &serde_json::Value| {
        value
            .as_str()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    connection["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|node| {
            Some(zuse_protocol::ChangeRequestPerson {
                login: text(&node["login"])?,
                name: text(&node["name"]),
                avatar_url: text(&node["avatarUrl"]),
            })
        })
        .collect()
}

impl GhPrMetadata {
    fn avatars(&self) -> std::collections::HashMap<String, String> {
        let mut avatars = std::collections::HashMap::new();
        if let Some(actor) = &self.author
            && let Some(url) = &actor.avatar_url
        {
            avatars.insert(actor.login.clone(), url.clone());
        }
        for connection in [&self.comments, &self.reviews].into_iter().flatten() {
            if let Some(nodes) = connection["nodes"].as_array() {
                for actor in nodes.iter().map(|node| &node["author"]) {
                    if let (Some(login), Some(url)) =
                        (actor["login"].as_str(), actor["avatarUrl"].as_str())
                    {
                        avatars.insert(login.to_owned(), url.to_owned());
                    }
                }
            }
        }
        avatars
    }
    /// Logins of the apps that commented or reviewed.
    fn bots(&self) -> std::collections::HashSet<String> {
        [&self.comments, &self.reviews]
            .into_iter()
            .flatten()
            .filter_map(|connection| connection["nodes"].as_array())
            .flatten()
            .map(|node| &node["author"])
            .filter(|author| author["__typename"] == "Bot")
            .filter_map(|author| author["login"].as_str().map(str::to_owned))
            .collect()
    }
    fn checks(&self) -> Option<Vec<zuse_protocol::ChangeRequestCheck>> {
        match self.status_check_rollup.as_ref()? {
            None => Some(Vec::new()),
            Some(rollup) => rollup.contexts.nodes.as_ref().map(|nodes| {
                nodes
                    .iter()
                    .filter(|node| !node.is_null())
                    .map(|node| {
                        // CheckRun and legacy StatusContext have different nullable fields.
                        let text =
                            |field: &str| node[field].as_str().unwrap_or_default().to_owned();
                        zuse_protocol::ChangeRequestCheck {
                            name: text("name"),
                            context: text("context"),
                            status: text("status"),
                            conclusion: text("conclusion"),
                            database_id: node["databaseId"].as_u64(),
                            started_at: text("startedAt"),
                            completed_at: text("completedAt"),
                            state: text("state"),
                            details_url: text("detailsUrl"),
                            target_url: text("targetUrl"),
                        }
                    })
                    .collect()
            }),
        }
    }

    fn into_fields(
        self,
    ) -> (
        String,
        zuse_protocol::change_request_assessment::ChangeRequestCi,
        Option<bool>,
        Option<bool>,
    ) {
        use zuse_protocol::change_request_assessment::{ChangeRequestCi, CiState};
        let ci = match self.status_check_rollup {
            None => ChangeRequestCi::default(),
            Some(None) => ChangeRequestCi {
                state: CiState::NoChecks,
                total_count: 0,
            },
            Some(Some(rollup)) => {
                let mut state = match rollup.state.as_str() {
                    "SUCCESS" => CiState::Passed,
                    "FAILURE" | "ERROR" => CiState::Failed,
                    "PENDING" | "EXPECTED" => CiState::Pending,
                    _ => CiState::Unknown,
                };
                let skipped: u64 = rollup
                    .contexts
                    .check_run_counts_by_state
                    .as_ref()
                    .into_iter()
                    .flatten()
                    .filter(|count| matches!(count.state.as_str(), "NEUTRAL" | "SKIPPED"))
                    .map(|count| count.count)
                    .fold(0u64, u64::saturating_add);
                if state == CiState::Passed && rollup.contexts.total_count == 0 {
                    state = CiState::NoChecks;
                }
                if state == CiState::Passed && skipped > 0 && skipped == rollup.contexts.total_count
                {
                    state = CiState::Skipped;
                }
                // Aggregate success must never hide failed/cancelled jobs, even if
                // GitHub does not consider them required for merging.
                if rollup
                    .contexts
                    .check_run_counts_by_state
                    .as_ref()
                    .into_iter()
                    .flatten()
                    .chain(
                        rollup
                            .contexts
                            .status_context_counts_by_state
                            .as_ref()
                            .into_iter()
                            .flatten(),
                    )
                    .any(|count| {
                        count.count > 0
                            && zuse_protocol::change_request_assessment::check_failed(&count.state)
                    })
                {
                    state = CiState::Failed;
                }
                if rollup
                    .commit
                    .as_ref()
                    .is_some_and(|commit| Some(commit.oid.as_str()) != self.head_ref_oid.as_deref())
                {
                    state = CiState::Unknown;
                }
                ChangeRequestCi {
                    state,
                    total_count: rollup.contexts.total_count,
                }
            }
        };
        let requested = self.review_requests.and_then(|requests| {
            let found = self
                .viewer_latest_review_request
                .as_ref()
                .is_some_and(|latest| {
                    requests
                        .nodes
                        .iter()
                        .flatten()
                        .any(|request| request.id == latest.id)
                });
            if found {
                Some(true)
            } else if requests.page_info.has_next_page {
                None
            } else {
                Some(false)
            }
        });
        (
            self.head_ref_oid.unwrap_or_default(),
            ci,
            self.viewer_did_author,
            requested,
        )
    }
}

fn present_nullable<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Debug, Deserialize)]
struct GhReviewRequestId {
    id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhReviewRequests {
    nodes: Vec<Option<GhReviewRequestId>>,
    page_info: GhPageInfo,
}

#[derive(Debug, Deserialize)]
struct GhCiRollup {
    state: String,
    contexts: GhCiCount,
    #[serde(default)]
    commit: Option<GhCiCommit>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhCiCount {
    total_count: u64,
    #[serde(default)]
    nodes: Option<Vec<serde_json::Value>>,
    #[serde(default)]
    check_run_counts_by_state: Option<Vec<GhCiStateCount>>,
    #[serde(default)]
    status_context_counts_by_state: Option<Vec<GhCiStateCount>>,
}

#[derive(Debug, Deserialize)]
struct GhCiCommit {
    oid: String,
}

#[derive(Debug, Deserialize)]
struct GhCiStateCount {
    state: String,
    count: u64,
}

#[derive(Debug, Deserialize)]
struct GhSearchResponse {
    data: GhSearchData,
    #[serde(default)]
    errors: Vec<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct GhSearchData {
    #[serde(default)]
    repository: Option<GhSearchRepository>,
    search: GhSearchConnection,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhSearchConnection {
    /// GitHub returns `null` for results the viewer cannot read (for
    /// example SAML-restricted repositories); those are skipped.
    nodes: Vec<Option<GhSearchPullRequest>>,
    #[serde(default)]
    issue_count: Option<u64>,
    #[serde(default)]
    page_info: Option<GhPageInfo>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhPageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhSearchRepository {
    name_with_owner: String,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum GhPullRequestState {
    Open,
    Closed,
    Merged,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum GhMergeability {
    Mergeable,
    Conflicting,
    Unknown,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum GhReviewDecision {
    Approved,
    ChangesRequested,
    ReviewRequired,
}

impl From<GhPullRequestState> for ChangeRequestState {
    fn from(state: GhPullRequestState) -> Self {
        match state {
            GhPullRequestState::Open => Self::Open,
            GhPullRequestState::Closed => Self::Closed,
            GhPullRequestState::Merged => Self::Merged,
        }
    }
}

impl From<GhMergeability> for ChangeRequestMergeability {
    fn from(mergeability: GhMergeability) -> Self {
        match mergeability {
            GhMergeability::Mergeable => Self::Mergeable,
            GhMergeability::Conflicting => Self::Conflicting,
            GhMergeability::Unknown => Self::Unknown,
        }
    }
}

impl From<GhReviewDecision> for ChangeRequestReviewDecision {
    fn from(decision: GhReviewDecision) -> Self {
        match decision {
            GhReviewDecision::Approved => Self::Approved,
            GhReviewDecision::ChangesRequested => Self::ChangesRequested,
            GhReviewDecision::ReviewRequired => Self::ReviewRequired,
        }
    }
}

#[derive(Debug, Deserialize)]
struct GhRepositoryOwner {
    login: String,
}

/// The default branch only matters to suppress historical terminal pull
/// requests on the default branch itself; skip the extra provider request
/// unless a terminal candidate could actually be suppressed.
fn needs_default_branch(source: &CheckoutSourceContext, candidates: &[GhPullRequest]) -> bool {
    candidates.iter().any(|candidate| {
        candidate.head_ref_name == source.branch.head_branch
            && !matches!(candidate.state, GhPullRequestState::Open)
    })
}

fn select_pull_request(
    provider: &str,
    source: &CheckoutSourceContext,
    default_branch: Option<&str>,
    candidates: Vec<GhPullRequest>,
) -> Result<Option<ChangeRequestSummary>, ChangeRequestError> {
    let expected_owner = source.branch.owner.as_deref();
    let on_default_branch = default_branch == Some(&source.branch.head_branch);
    let mut matching: Vec<GhPullRequest> = candidates
        .into_iter()
        .filter(|candidate| candidate.head_ref_name == source.branch.head_branch)
        .filter(|candidate| {
            expected_owner.is_some_and(|owner| {
                candidate
                    .head_repository_owner
                    .login
                    .eq_ignore_ascii_case(owner)
            }) || (expected_owner.is_none() && !candidate.is_cross_repository)
        })
        .filter(|candidate| {
            !on_default_branch || matches!(candidate.state, GhPullRequestState::Open)
        })
        .collect();

    matching.sort_by(|left, right| {
        let left_open = matches!(left.state, GhPullRequestState::Open);
        let right_open = matches!(right.state, GhPullRequestState::Open);
        right_open
            .cmp(&left_open)
            .then_with(|| right.updated_at.cmp(&left.updated_at))
            .then_with(|| right.number.cmp(&left.number))
    });

    matching
        .into_iter()
        .next()
        .map(|pull_request| to_summary(provider, pull_request))
        .transpose()
}

fn to_summary(
    provider: &str,
    pull_request: GhPullRequest,
) -> Result<ChangeRequestSummary, ChangeRequestError> {
    if pull_request.number == 0
        || pull_request.title.trim().is_empty()
        || pull_request.base_ref_name.trim().is_empty()
        || pull_request.head_ref_name.trim().is_empty()
    {
        return Err(ChangeRequestError::Decode);
    }
    let url =
        reqwest::Url::parse(pull_request.url.trim()).map_err(|_| ChangeRequestError::Decode)?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(ChangeRequestError::Decode);
    }

    Ok(ChangeRequestSummary {
        provider: provider.to_owned(),
        number: pull_request.number,
        title: pull_request.title,
        url: url.to_string(),
        state: pull_request.state.into(),
        base_ref: pull_request.base_ref_name,
        head_ref: pull_request.head_ref_name,
        is_draft: pull_request.is_draft,
        review_decision: match pull_request.review_decision.as_deref() {
            Some("APPROVED") => ChangeRequestReviewDecision::Approved,
            Some("CHANGES_REQUESTED") => ChangeRequestReviewDecision::ChangesRequested,
            Some("REVIEW_REQUIRED") => ChangeRequestReviewDecision::ReviewRequired,
            _ => ChangeRequestReviewDecision::Unknown,
        },
    })
}

fn to_list_item(
    pull_request: GhSearchPullRequest,
) -> Result<ChangeRequestListItem, ChangeRequestError> {
    let repository = pull_request.repository.name_with_owner.trim();
    let mut repository_parts = repository.split('/');
    let owner = repository_parts.next().unwrap_or_default();
    let name = repository_parts.next().unwrap_or_default();
    if pull_request.number == 0
        || owner.is_empty()
        || name.is_empty()
        || repository_parts.next().is_some()
        || repository.chars().any(char::is_whitespace)
    {
        return Err(ChangeRequestError::Decode);
    }

    let title = pull_request
        .title
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if title.is_empty() {
        return Err(ChangeRequestError::Decode);
    }
    let url =
        reqwest::Url::parse(pull_request.url.trim()).map_err(|_| ChangeRequestError::Decode)?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(ChangeRequestError::Decode);
    }
    let (head_ref_oid, ci, authored, requested) = pull_request.metadata.into_fields();
    Ok(ChangeRequestListItem {
        provider: "github".into(),
        author: pull_request.author.unwrap_or_default(),
        head_ref_oid,
        ci,
        viewer_did_author: authored,
        viewer_review_requested: requested,
        repository: repository.into(),
        number: pull_request.number,
        title,
        url: url.to_string(),
        state: pull_request.state.into(),
        is_draft: pull_request.is_draft,
        review_decision: pull_request
            .review_decision
            .map(Into::into)
            .unwrap_or_default(),
        additions: pull_request.additions,
        deletions: pull_request.deletions,
        mergeability: pull_request.mergeable.into(),
        created_at: pull_request.created_at,
        updated_at: pull_request.updated_at,
    })
}

pub(crate) fn parse_pr_url_parts(url: &str) -> Option<(String, String, u64)> {
    let parsed = reqwest::Url::parse(url).ok()?;
    let parts: Vec<_> = parsed.path().trim_matches('/').split('/').collect();
    if parts.len() == 4 && parts[2] == "pull" {
        let number = parts[3].parse::<u64>().ok()?;
        Some((parts[0].to_owned(), parts[1].to_owned(), number))
    } else {
        None
    }
}

pub(crate) fn validated_pull_request_url(raw: &str) -> Result<String, ChangeRequestError> {
    let url = reqwest::Url::parse(raw).map_err(|_| ChangeRequestError::UnsupportedRepository)?;
    let parts: Vec<_> = url.path().trim_matches('/').split('/').collect();
    if url.scheme() != "https"
        || url.host_str() != Some("github.com")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || parts.len() != 4
        || parts[2] != "pull"
        || parts[0].is_empty()
        || parts[1].is_empty()
        || !parts[0..2].iter().all(|part| {
            part.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        })
        || parts[3]
            .parse::<u64>()
            .ok()
            .is_none_or(|number| number == 0)
    {
        return Err(ChangeRequestError::UnsupportedRepository);
    }
    Ok(format!(
        "https://github.com/{}/{}/pull/{}",
        parts[0], parts[1], parts[3]
    ))
}

/// GitHub's reason for refusing a write, as one readable line: the CLI's
/// last non-empty stderr line, without its "X " / "! " status glyphs or the
/// "gh: " that `gh api` starts it with.
fn github_refusal(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let line = text
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .unwrap_or_default();
    // gh marks failures with an "X " (or "!", "✗") status prefix.
    let line = line
        .strip_prefix("X ")
        .or_else(|| line.strip_prefix("gh: "))
        .unwrap_or(line)
        .trim_start_matches(|c: char| !c.is_alphanumeric())
        .chars()
        .filter(|c| !c.is_control())
        .take(300)
        .collect::<String>();
    if line.is_empty() {
        "GitHub refused the change.".into()
    } else {
        line
    }
}

fn classify_github_failure(stderr: &[u8]) -> ChangeRequestError {
    let stderr = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    // An older `gh` rejects what it predates. Its usage follows, so the last
    // line would pass for GitHub's reason.
    if stderr.contains("unknown json field")
        || stderr.starts_with("unknown command ")
        || stderr.starts_with("unknown flag: ")
    {
        ChangeRequestError::CliOutdated
    } else if stderr.contains("rate limit") || stderr.contains("secondary rate") {
        ChangeRequestError::RateLimited
    } else if stderr.contains("not logged")
        || stderr.contains("authentication")
        || stderr.contains("authenticate")
        || stderr.contains("gh auth login")
        || stderr.contains("bad credentials")
    {
        ChangeRequestError::Authentication
    } else {
        ChangeRequestError::CommandFailed
    }
}

fn classify_run_error(error: ProcessRunError) -> ChangeRequestError {
    match error {
        ProcessRunError::Spawn(io::ErrorKind::NotFound) => ChangeRequestError::CliUnavailable,
        ProcessRunError::Timeout => ChangeRequestError::Timeout,
        ProcessRunError::Authentication => ChangeRequestError::Authentication,
        ProcessRunError::Spawn(_) | ProcessRunError::Io => ChangeRequestError::CommandFailed,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProcessRequest {
    program: String,
    args: Vec<String>,
    /// Written to the child's standard input, which is then closed.
    stdin: Option<Vec<u8>>,
    cwd: Option<PathBuf>,
    env: Vec<(String, String)>,
    timeout: Duration,
    output_limit: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProcessOutput {
    success: bool,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    stdout_truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProcessRunError {
    Authentication,
    Spawn(io::ErrorKind),
    Timeout,
    Io,
}

#[async_trait]
trait ProcessRunner: Send + Sync {
    async fn run(&self, request: ProcessRequest) -> Result<ProcessOutput, ProcessRunError>;
}

struct SystemProcessRunner;

#[async_trait]
impl ProcessRunner for SystemProcessRunner {
    async fn run(&self, request: ProcessRequest) -> Result<ProcessOutput, ProcessRunError> {
        let mut command = tokio::process::Command::new(&request.program);
        if request.program == "gh" {
            zuse_providers::compose_login_shell_path(&mut command);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.as_std_mut().creation_flags(0x08000000);
        }
        command.args(&request.args);
        if let Some(cwd) = &request.cwd {
            command.current_dir(cwd);
        }
        command
            .envs(request.env)
            .stdin(if request.stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command
            .spawn()
            .map_err(|error| ProcessRunError::Spawn(error.kind()))?;
        let stdout = child.stdout.take().ok_or(ProcessRunError::Io)?;
        let stderr = child.stderr.take().ok_or(ProcessRunError::Io)?;
        let input = child.stdin.take().zip(request.stdin);
        let completed = tokio::time::timeout(request.timeout, async {
            tokio::try_join!(
                child.wait(),
                read_capped(stdout, request.output_limit),
                read_capped(stderr, request.output_limit),
                async {
                    // A child that exits without reading reports through its
                    // status; a broken pipe here is not the failure.
                    if let Some((mut pipe, bytes)) = input {
                        let _ = pipe.write_all(&bytes).await;
                    }
                    Ok(())
                },
            )
        })
        .await;

        let (status, (stdout, stdout_truncated), (stderr, _stderr_truncated), ()) = match completed
        {
            Ok(Ok(output)) => output,
            Ok(Err(_)) => return Err(ProcessRunError::Io),
            Err(_) => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                return Err(ProcessRunError::Timeout);
            }
        };
        Ok(ProcessOutput {
            success: status.success(),
            stdout,
            stderr,
            stdout_truncated,
        })
    }
}

async fn read_capped(
    mut reader: impl AsyncRead + Unpin,
    limit: usize,
) -> io::Result<(Vec<u8>, bool)> {
    let mut output = Vec::with_capacity(limit.min(16 * 1024));
    let mut buffer = [0_u8; 8 * 1024];
    let mut truncated = false;
    loop {
        let read = reader.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        let remaining = limit.saturating_sub(output.len());
        let keep = read.min(remaining);
        output.extend_from_slice(&buffer[..keep]);
        truncated |= keep < read;
    }
    Ok((output, truncated))
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use std::sync::Mutex;

    use super::*;

    /// A report goes to Zuse's own repository as written, and only an address
    /// there counts as an answer.
    #[tokio::test]
    async fn a_bug_report_becomes_an_issue_in_zuse_s_repository() {
        use axum::{Json, Router, routing::post};
        use serde_json::{Value, json};
        let app = Router::new().route(
            "/repos/opcodehq/zuse/issues",
            post(|Json(issue): Json<Value>| async move {
                assert_eq!(issue["labels"], json!(["bug"]));
                assert_eq!(issue["body"], "It jumps");
                let host = match issue["title"].as_str() {
                    Some("Tabs jump") => "github.com",
                    _ => "example.com",
                };
                let url = format!("https://{host}/opcodehq/zuse/issues/7");
                (
                    axum::http::StatusCode::CREATED,
                    Json(json!({"html_url": url})),
                )
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let mut github = GitHubCli::with_runner(FakeProcessRunner::with_responses([]));
        github.http = Some(crate::github_http::GitHubHttpClient::with_test_server(
            &address, "test",
        ));
        assert_eq!(
            github.report_bug("Tabs jump", "It jumps").await.unwrap(),
            "https://github.com/opcodehq/zuse/issues/7"
        );
        let elsewhere = github.report_bug("Other", "It jumps").await;
        assert!(matches!(elsewhere, Err(ChangeRequestError::Decode)));
        server.abort();
    }

    #[derive(Default)]
    pub(super) struct FakeProcessRunner {
        requests: Mutex<Vec<ProcessRequest>>,
        responses: Mutex<VecDeque<Result<ProcessOutput, ProcessRunError>>>,
    }

    impl FakeProcessRunner {
        pub(super) fn with_responses(
            responses: impl IntoIterator<Item = Result<ProcessOutput, ProcessRunError>>,
        ) -> Arc<Self> {
            Arc::new(Self {
                requests: Mutex::new(Vec::new()),
                responses: Mutex::new(responses.into_iter().collect()),
            })
        }

        pub(super) fn requests(&self) -> Vec<ProcessRequest> {
            self.requests.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl ProcessRunner for FakeProcessRunner {
        async fn run(&self, request: ProcessRequest) -> Result<ProcessOutput, ProcessRunError> {
            self.requests.lock().unwrap().push(request);
            // Let competing callers reach the in-flight cache before completion.
            tokio::task::yield_now().await;
            self.responses
                .lock()
                .unwrap()
                .pop_front()
                .expect("missing fake process response")
        }
    }

    pub(super) fn command_success(
        stdout: impl Into<Vec<u8>>,
    ) -> Result<ProcessOutput, ProcessRunError> {
        Ok(ProcessOutput {
            success: true,
            stdout: stdout.into(),
            stderr: Vec::new(),
            stdout_truncated: false,
        })
    }

    #[test]
    fn ssh_host_aliases_resolve_only_from_safe_ssh_remotes() {
        assert!(is_ssh_remote("git@github-work:acme/zuse.git"));
        assert!(is_ssh_remote("ssh://git@github-work/acme/zuse.git"));
        assert!(!is_ssh_remote("https://github-work/acme/zuse.git"));
        assert!(valid_ssh_alias("github-work"));
        assert!(valid_ssh_alias("gh.work_2"));
        for alias in ["", "-oProxyCommand=x", "a b", "user@host", "host:22", "a;b"] {
            assert!(!valid_ssh_alias(alias), "{alias}");
        }
        let config = "user git\nhostname github.com\nport 22\n";
        assert_eq!(ssh_config_hostname(config), Some("github.com"));
        assert_eq!(ssh_config_hostname("user git\n"), None);
    }

    #[test]
    fn pr_detail_rejects_unsafe_or_non_pr_targets() {
        for url in [
            "--help",
            "https://example.com/a/b/pull/1",
            "http://github.com/a/b/pull/1",
            "https://github.com/a/b/issues/1",
            "https://github.com/a/b/pull/0",
            "https://user@github.com/a/b/pull/1",
            "https://github.com/a/b/pull/1/files",
        ] {
            assert!(validated_pull_request_url(url).is_err(), "{url}");
        }
        assert_eq!(
            validated_pull_request_url("https://github.com/a/b/pull/12#discussion").unwrap(),
            "https://github.com/a/b/pull/12"
        );
    }

    #[tokio::test]
    async fn merge_requires_the_displayed_head_when_supplied() {
        use zuse_protocol::{ChangeRequestMergeMethod, ChangeRequestUpdate};
        let runner = FakeProcessRunner::with_responses([command_success(Vec::new())]);
        let github = GitHubCli::with_runner(runner.clone());
        let head = "a".repeat(40);
        let update = ChangeRequestUpdate::Merge {
            method: ChangeRequestMergeMethod::Squash,
        };
        assert_eq!(
            github
                .update_pull_request_at_head(
                    "https://github.com/acme/app/pull/1",
                    update.clone(),
                    Some(&head)
                )
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            runner.requests()[0].args,
            [
                "pr",
                "merge",
                "https://github.com/acme/app/pull/1",
                "--squash",
                "--match-head-commit",
                &head
            ]
        );
        assert_eq!(
            github
                .update_pull_request_at_head(
                    "https://github.com/acme/app/pull/1",
                    update,
                    Some("invalid")
                )
                .await
                .unwrap_err(),
            ChangeRequestError::Decode
        );
        assert_eq!(
            runner.requests().len(),
            1,
            "invalid head never reaches the provider"
        );
    }
}
