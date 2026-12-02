//! Pushes to a contributor's fork. GitHub lets a maintainer push to the head
//! branch of a pull request from a fork when its author allows edits by
//! maintainers. The usual Git grant cannot: it is narrowed to the base
//! repository, and the push goes to the fork, which is outside that list. The
//! user's own token can, so the server hands it out for one fork at a time and
//! only while an open pull request on the base repository comes from that fork
//! and allows maintainer edits. GitHub still limits the push to that branch.
use super::*;

const PAGE_SIZE: usize = 100;
const MAX_PAGES: usize = 10;
/// Open pull requests from one fork that are read in full.
const MAX_CANDIDATES: usize = 5;
const MAX_PAGE_BYTES: usize = 8 * 1024 * 1024;

/// What the open pull requests on the base repository say about one fork.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum ForkPull {
    /// An open pull request from the fork allows edits by maintainers.
    Editable,
    /// Open pull requests come from the fork, and none allows edits.
    Locked,
    /// No open pull request comes from the fork.
    Missing,
}

impl NativeGithub {
    /// The user's token for a push to `fork`, the head repository of an open
    /// pull request on `repository` that allows edits by maintainers. The
    /// base repository must pass the same installation checks as
    /// [`Self::scoped_git`].
    pub async fn fork_push_git(
        &self,
        owner: &str,
        actor: &str,
        repository: &str,
        fork: &str,
    ) -> Result<ScopedGitCredential, ApiError> {
        if !self.enabled(owner) {
            return Err(ApiError::forbidden("github_native_disabled"));
        }
        if !valid_repository(repository)
            || !valid_repository(fork)
            || fork.eq_ignore_ascii_case(repository)
        {
            return Err(ApiError::bad_request("invalid_github_repository"));
        }
        let (credentials, links) = tokio::join!(
            self.credentials(actor),
            self.repository_links(owner, repository),
        );
        let credentials = credentials?;
        let (scope_epoch, links) = links?;
        let token = credentials.access_token.as_str();
        let before = self.credential_binding(actor, token).await?;
        let (installation, pull) = tokio::join!(
            self.verify_repository_links(owner, repository, token, scope_epoch, links),
            fork_pull(&self.http, &self.config.api_origin, token, repository, fork),
        );
        let (installation, scope_epoch) = installation?;
        match pull? {
            ForkPull::Editable => {}
            ForkPull::Locked => return Err(ApiError::conflict("github_fork_edits_not_allowed")),
            ForkPull::Missing => {
                return Err(ApiError::conflict("github_fork_pull_request_missing"));
            }
        }
        let expiry = user_token_expiry(credentials.expires_at, now())?;
        let (after, still_allowed) = tokio::join!(
            self.credential_binding(actor, token),
            self.installation_still_allows(owner, installation, scope_epoch, repository),
        );
        git_credential(&before, after?, still_allowed?, installation, token, expiry)
    }
}

fn valid_repository(repository: &str) -> bool {
    repository
        .split_once('/')
        .is_some_and(|(owner, name)| valid_component(owner) && valid_component(name))
}

/// The user's token is not narrowed, so its own expiry is the provider's.
/// `credentials` refreshes a token a minute before it expires, so one that
/// ran short during the checks is refreshed on the next try.
fn user_token_expiry(expires_at: Option<i64>, at: i64) -> Result<ScopedTokenExpiry, ApiError> {
    let lease = at.saturating_add(GUEST_LEASE_MS);
    let provider_expires_at = expires_at.unwrap_or(lease);
    if provider_expires_at <= at.saturating_add(10_000) {
        return Err(unavailable());
    }
    Ok(ScopedTokenExpiry {
        authority_expires_at: provider_expires_at.min(lease),
        provider_expires_at,
    })
}

fn from_fork(pull: &Value, fork: &str) -> bool {
    let repo = &pull["head"]["repo"];
    repo["fork"] == true
        && repo["full_name"]
            .as_str()
            .is_some_and(|name| name.eq_ignore_ascii_case(fork))
}

/// Read the open pull requests on `repository` as the user. The list omits
/// `maintainer_can_modify`, so a pull request from the fork is read again.
pub(super) async fn fork_pull(
    http: &reqwest::Client,
    api: &reqwest::Url,
    token: &str,
    repository: &str,
    fork: &str,
) -> Result<ForkPull, ApiError> {
    let mut candidates = Vec::new();
    let mut complete = false;
    // Construct each page ourselves. Never follow a token-bearing foreign Link.
    for page in 1..=MAX_PAGES {
        let pulls = get(
            http,
            api,
            &format!("repos/{repository}/pulls?state=open&per_page={PAGE_SIZE}&page={page}"),
            token,
        )
        .await?;
        let pulls = pulls.as_array().ok_or_else(unavailable)?;
        candidates.extend(
            pulls
                .iter()
                .filter(|pull| from_fork(pull, fork))
                .filter_map(|pull| pull["number"].as_u64()),
        );
        if pulls.len() < PAGE_SIZE {
            complete = true;
            break;
        }
    }
    let mut locked = false;
    for number in candidates.iter().take(MAX_CANDIDATES) {
        let pull = get(
            http,
            api,
            &format!("repos/{repository}/pulls/{number}"),
            token,
        )
        .await?;
        if pull["state"] != "open" || !from_fork(&pull, fork) {
            continue;
        }
        if pull["maintainer_can_modify"] == true {
            return Ok(ForkPull::Editable);
        }
        locked = true;
    }
    // A list cut short, or candidates left unread, may hide the pull request.
    if !complete || candidates.len() > MAX_CANDIDATES {
        return Err(unavailable());
    }
    Ok(if locked {
        ForkPull::Locked
    } else {
        ForkPull::Missing
    })
}

async fn get(
    http: &reqwest::Client,
    api: &reqwest::Url,
    path: &str,
    token: &str,
) -> Result<Value, ApiError> {
    // Paths are built only from validated ASCII components and numbers. The
    // request carries the user's token: never log it or its headers.
    let url = api.join(path).map_err(|_| unavailable())?;
    let mut response = http
        .get(url)
        .bearer_auth(token)
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", "Zuse-GitHub-Authority")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()
        .await
        .map_err(|_| unavailable())?;
    match response.status().as_u16() {
        200 => {}
        401 => return Err(reconnect()),
        403 | 404 => return Err(ApiError::forbidden("github_repository_access_denied")),
        _ => return Err(unavailable()),
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| unavailable())? {
        if bytes.len() + chunk.len() > MAX_PAGE_BYTES {
            return Err(unavailable());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| unavailable())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Json, Router,
        extract::{Path, Query},
        http::{HeaderMap, StatusCode},
        routing::get as route,
    };
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

    fn pull(head: &str, fork: bool, editable: bool) -> Value {
        static NUMBER: AtomicU64 = AtomicU64::new(1);
        json!({"number":NUMBER.fetch_add(1, Ordering::SeqCst),"state":"open","maintainer_can_modify":editable,"head":{"ref":"feature","repo":{"full_name":head,"fork":fork}}})
    }

    /// Serves `pages` like GitHub: the list omits `maintainer_can_modify`,
    /// the detail has it. Answers 401 to any other token.
    async fn serve(pages: Vec<Vec<Value>>) -> (reqwest::Url, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let details: Arc<HashMap<u64, Value>> = Arc::new(
            pages
                .iter()
                .flatten()
                .map(|pull| (pull["number"].as_u64().unwrap(), pull.clone()))
                .collect(),
        );
        let pages = Arc::new(pages);
        let list_calls = calls.clone();
        let authorized = |headers: &HeaderMap| headers["authorization"] == "Bearer user-token";
        let app = Router::new()
            .route(
                "/repos/team/project/pulls",
                route(
                    move |headers: HeaderMap, Query(query): Query<HashMap<String, String>>| {
                        let pages = pages.clone();
                        let calls = list_calls.clone();
                        async move {
                            calls.fetch_add(1, Ordering::SeqCst);
                            if !authorized(&headers) {
                                return (StatusCode::UNAUTHORIZED, Json(json!({})));
                            }
                            assert_eq!(query["state"], "open");
                            let page: usize = query["page"].parse().unwrap();
                            let listed = pages
                                .get(page - 1)
                                .cloned()
                                .unwrap_or_default()
                                .into_iter()
                                .map(|mut pull| {
                                    pull.as_object_mut()
                                        .unwrap()
                                        .remove("maintainer_can_modify");
                                    pull
                                })
                                .collect();
                            (StatusCode::OK, Json(Value::Array(listed)))
                        }
                    },
                ),
            )
            .route(
                "/repos/team/project/pulls/{number}",
                route(move |headers: HeaderMap, Path(number): Path<u64>| {
                    let details = details.clone();
                    async move {
                        assert!(authorized(&headers));
                        Json(details[&number].clone())
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (format!("http://{address}/").parse().unwrap(), calls)
    }

    async fn ask(api: &reqwest::Url, token: &str, fork: &str) -> Result<ForkPull, ApiError> {
        fork_pull(&reqwest::Client::new(), api, token, "team/project", fork).await
    }

    #[tokio::test]
    async fn only_an_open_pull_request_from_the_fork_that_allows_edits_opens_it() {
        let mut closed = pull("closed/project", true, true);
        closed["state"] = json!("closed");
        let (api, _) = serve(vec![vec![
            pull("contributor/project", true, true),
            pull("locked/project", true, false),
            pull("team/project", false, true),
            pull("lookalike/project", false, true),
            closed,
        ]])
        .await;
        let token = "user-token";
        assert_eq!(
            ask(&api, token, "contributor/project").await.unwrap(),
            ForkPull::Editable
        );
        assert_eq!(
            ask(&api, token, "Contributor/Project").await.unwrap(),
            ForkPull::Editable
        );
        assert_eq!(
            ask(&api, token, "locked/project").await.unwrap(),
            ForkPull::Locked
        );
        // The detail says closed even though the list still had it.
        assert_eq!(
            ask(&api, token, "closed/project").await.unwrap(),
            ForkPull::Missing
        );
        // A head that is not a fork never opens a push.
        assert_eq!(
            ask(&api, token, "lookalike/project").await.unwrap(),
            ForkPull::Missing
        );
        assert_eq!(
            ask(&api, token, "stranger/project").await.unwrap(),
            ForkPull::Missing
        );
    }

    #[tokio::test]
    async fn later_pages_are_searched_and_a_truncated_list_is_not_an_answer() {
        let first: Vec<_> = (0..PAGE_SIZE)
            .map(|i| pull(&format!("someone{i}/project"), true, false))
            .collect();
        let (api, calls) = serve(vec![first, vec![pull("late/project", true, true)]]).await;
        assert_eq!(
            ask(&api, "user-token", "late/project").await.unwrap(),
            ForkPull::Editable
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        let pages: Vec<Vec<Value>> = (0..MAX_PAGES)
            .map(|page| {
                (0..PAGE_SIZE)
                    .map(|i| pull(&format!("someone{page}x{i}/project"), true, false))
                    .collect()
            })
            .collect();
        let (api, calls) = serve(pages).await;
        assert_eq!(
            ask(&api, "user-token", "hidden/project")
                .await
                .unwrap_err()
                .code,
            "cloud_github_unavailable"
        );
        assert_eq!(calls.load(Ordering::SeqCst), MAX_PAGES);
    }

    #[tokio::test]
    async fn a_revoked_user_token_asks_for_a_reconnect_and_a_dead_api_fails_closed() {
        let (api, _) = serve(vec![vec![pull("contributor/project", true, true)]]).await;
        assert_eq!(
            ask(&api, "revoked", "contributor/project")
                .await
                .unwrap_err()
                .code,
            "github_reconnect_required"
        );
        let dead: reqwest::Url = "http://127.0.0.1:9/".parse().unwrap();
        assert_eq!(
            ask(&dead, "user-token", "contributor/project")
                .await
                .unwrap_err()
                .code,
            "cloud_github_unavailable"
        );
    }

    #[test]
    fn the_user_token_lease_never_outlives_the_token_or_the_guest_limit() {
        let at = 1_700_000_000_000i64;
        let soon = user_token_expiry(Some(at + 600_000), at).unwrap();
        assert_eq!(soon.authority_expires_at, at + 600_000);
        assert_eq!(soon.provider_expires_at, at + 600_000);
        let later = user_token_expiry(Some(at + 8 * 3_600_000), at).unwrap();
        assert_eq!(later.authority_expires_at, at + GUEST_LEASE_MS);
        assert_eq!(later.provider_expires_at, at + 8 * 3_600_000);
        let unbounded = user_token_expiry(None, at).unwrap();
        assert_eq!(unbounded.authority_expires_at, at + GUEST_LEASE_MS);
        // A token that ran short during the checks is refreshed next time.
        assert!(user_token_expiry(Some(at + 30_000), at).is_ok());
        assert_eq!(
            user_token_expiry(Some(at + 5_000), at).err().unwrap().code,
            "cloud_github_unavailable"
        );
    }

    #[test]
    fn a_fork_must_be_another_valid_repository() {
        assert!(valid_repository("contributor/project"));
        for bad in [
            "contributor",
            "a/b/c",
            "../project",
            "contributor/..",
            "a b/c",
        ] {
            assert!(!valid_repository(bad), "{bad}");
        }
    }
}
