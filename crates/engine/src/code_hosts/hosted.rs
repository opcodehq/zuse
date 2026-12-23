//! What every host but GitHub shares: cached and joined reads, polling,
//! input checks, and errors in words.
use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::Value;
use zuse_protocol::change_request_assessment::{
    CiState, check_failed, check_status, valid_head_oid,
};
use zuse_protocol::{ChangeRequestCheck, ChangeRequestMergeMethod, ChangeRequestState};

use super::address::{self, Target};
use super::connections::Connection;
use super::http::{Failure, Http, Pause};
use super::*;
use crate::source_control_refresh::RefreshHub;

/// One host's REST API: requests and response mapping, nothing else.
#[async_trait]
pub(super) trait HostApi: Send + Sync {
    /// The signed-in account's login, or empty for a token that has none.
    async fn viewer(&self) -> std::result::Result<String, Failure>;
    /// Which of the two servers with Gitea's API this is.
    async fn is_forgejo(&self) -> bool {
        false
    }
    /// Everything the pane shows. `url`, `number`, `host`, the CI rollup and
    /// the viewer are filled in by the caller.
    async fn detail(&self, target: &Target) -> std::result::Result<ChangeRequestDetail, Failure>;
    /// What changes when the request does: its state, head, reviews, comments
    /// and checks, in as few requests as the host allows.
    async fn stamp(&self, target: &Target) -> std::result::Result<Value, Failure>;
    /// The least time between two stamps, so watching stays far below the
    /// host's request limit.
    fn pace(&self, _checks_running: bool) -> Duration {
        REFRESHED
    }
    /// A unified diff, of `(head, base)` when given.
    async fn diff(
        &self,
        target: &Target,
        revisions: Option<(&str, &str)>,
    ) -> std::result::Result<String, Failure>;
    async fn commit_diff(
        &self,
        repository: &str,
        oid: &str,
    ) -> std::result::Result<String, Failure>;
    async fn comment(
        &self,
        target: &Target,
        body: &str,
    ) -> std::result::Result<ChangeRequestComment, Failure>;
    async fn update(
        &self,
        target: &Target,
        update: ChangeRequestUpdate,
        head: Option<&str>,
    ) -> std::result::Result<(), Failure>;
    async fn list(
        &self,
        repository: &str,
        filter: ChangeRequestFilter,
        page: u32,
    ) -> std::result::Result<Listed, Failure>;
    /// Requests from this repository's `branch`, newest first, and the
    /// repository's default branch.
    async fn find(
        &self,
        repository: &str,
        branch: &str,
    ) -> std::result::Result<(Vec<Found>, String), Failure>;
    async fn create(&self, request: &NewPullRequest<'_>) -> std::result::Result<Target, Failure>;
    /// A failed check's log. `None` when the host has none for it.
    async fn log(
        &self,
        target: &Target,
        check: &ChangeRequestCheck,
    ) -> std::result::Result<Option<String>, Failure>;
}

pub(super) struct Listed {
    /// Repository, URL and provider are filled in by the caller.
    pub(super) items: Vec<zuse_protocol::ChangeRequestListItem>,
    pub(super) total: Option<u64>,
    pub(super) more: bool,
}

pub(super) struct Found {
    pub(super) target: Target,
    pub(super) summary: ChangeRequestSummary,
}

type Read = Result<Value>;
type Slot = Arc<tokio::sync::Mutex<Option<(Instant, Read)>>>;
type Poll = Arc<tokio::sync::Mutex<Option<Polled>>>;

/// What the last poll of a request saw.
struct Polled {
    checked: Instant,
    /// When everything was last read.
    read: Instant,
    stamp: Value,
}

const FRESH: Duration = Duration::from_secs(5 * 60);
const REFRESHED: Duration = Duration::from_secs(15);
const FAILED: Duration = Duration::from_secs(60);
/// A stamp can miss a change, such as an edited comment, so a watched request
/// is still read in full this often.
const REREAD: Duration = Duration::from_secs(10 * 60);
const CAPACITY: usize = 256;
const LOG_LIMIT: usize = 48 * 1024;
const JOB_LOG_LIMIT: usize = 16 * 1024;

#[derive(Default)]
pub(super) struct Shared {
    pub(super) refresh: RefreshHub,
    reads: Mutex<HashMap<String, Slot>>,
    /// By the key of the read each one keeps current.
    polls: Mutex<HashMap<String, Poll>>,
    pauses: Mutex<HashMap<String, Pause>>,
    /// Diffs of two fixed commits, which never change.
    pub(super) kept: Kept,
}

pub(super) type Kept = Arc<Mutex<HashMap<String, Arc<str>>>>;

impl Shared {
    /// Reads already running finish into their old slot, which nobody reads.
    pub(super) fn clear(&self) {
        self.lock().clear();
        self.polls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.pauses
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    fn drop_reads(&self, url: &str) {
        self.lock().retain(|key, _| !key.contains(url));
    }

    fn poll(&self, key: &str) -> Poll {
        let mut polls = self.polls.lock().unwrap_or_else(PoisonError::into_inner);
        if polls.len() >= CAPACITY && !polls.contains_key(key) {
            polls.retain(|_, poll| Arc::strong_count(poll) > 1);
        }
        polls.entry(key.to_owned()).or_default().clone()
    }

    /// The last good answer, however old. `None` once a write dropped it.
    async fn last(&self, key: &str) -> Option<Value> {
        let slot = self.lock().get(key)?.clone();
        let slot = slot.lock().await;
        slot.as_ref()?.1.as_ref().ok().cloned()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Slot>> {
        self.reads.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn pause(&self, id: &str) -> Pause {
        self.pauses
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(id.to_owned())
            .or_default()
            .clone()
    }

    /// Identical reads wait for the running one and share its answer.
    async fn read(
        &self,
        key: String,
        refresh: bool,
        fetch: impl std::future::Future<Output = Read> + Send,
    ) -> Read {
        let slot = {
            let mut reads = self.lock();
            if reads.len() >= CAPACITY && !reads.contains_key(&key) {
                reads.retain(|_, slot| Arc::strong_count(slot) > 1);
            }
            reads.entry(key).or_default().clone()
        };
        let mut slot = slot.lock().await;
        if let Some((at, result)) = slot.as_ref() {
            let ttl = match (result, refresh) {
                (Ok(_), false) => FRESH,
                (Ok(_), true) => REFRESHED,
                (Err(_), false) => FAILED,
                (Err(_), true) => Duration::ZERO,
            };
            if at.elapsed() < ttl {
                return result.clone();
            }
        }
        let result = fetch.await;
        *slot = Some((Instant::now(), result.clone()));
        result
    }
}

/// One signed-in host.
#[derive(Clone)]
pub(crate) struct Hosted {
    hosts: CodeHosts,
    connection: Arc<Connection>,
    api: Arc<dyn HostApi>,
}

impl Hosted {
    pub(super) fn new(hosts: &CodeHosts, connection: Connection) -> Self {
        let http = Http {
            client: hosts.inner.client.clone(),
            api: hosts.inner.connections.api(&connection),
            auth: connection.auth(),
            pause: hosts.inner.shared.pause(&connection.id),
        };
        let site = connection.site.clone();
        let viewer = connection.account.clone().unwrap_or_default();
        let api: Arc<dyn HostApi> = match connection.kind {
            CodeHostKind::Bitbucket => Arc::new(bitbucket::Bitbucket { http, viewer }),
            CodeHostKind::Gitea => Arc::new(gitea::Gitea { http, viewer }),
            CodeHostKind::Azure => Arc::new(azure::Azure {
                http,
                site,
                viewer,
                kept: hosts.inner.shared.kept.clone(),
            }),
            // GitHub never has a saved connection.
            CodeHostKind::Gitlab | CodeHostKind::Github => {
                Arc::new(gitlab::Gitlab { http, site, viewer })
            }
        };
        Self {
            hosts: hosts.clone(),
            connection: Arc::new(connection),
            api,
        }
    }

    /// The account behind this sign-in, or why it stopped working.
    pub(super) async fn check(&self) -> std::result::Result<Option<String>, String> {
        match self.api.viewer().await {
            Ok(account) => Ok((!account.is_empty()).then_some(account)),
            Err(failure) => Err(self.describe(failure.into())),
        }
    }

    fn shared(&self) -> &Shared {
        &self.hosts.inner.shared
    }

    fn target(&self, url: &str) -> Result<(String, Target)> {
        let (_, url) = address::canonical(url).ok_or(ChangeRequestError::UnsupportedRepository)?;
        let target = address::target(self.connection.kind, &self.connection.site, &url)
            .ok_or(ChangeRequestError::UnsupportedRepository)?;
        Ok((url, target))
    }

    fn url(&self, target: &Target) -> String {
        address::link(self.connection.kind, &self.connection.site, target)
    }

    async fn fetch(&self, url: &str, target: &Target) -> Result<ChangeRequestDetail> {
        let mut detail = self.api.detail(target).await?;
        detail.url = url.to_owned();
        detail.number = target.number;
        // A host that knows what the repository allows has narrowed this.
        let host = detail.host.get_or_insert_with(|| self.connection.info());
        host.name = self.connection.name().into();
        // One whose people go by names that aren't unique has done this by id.
        if detail.viewer_did_author.is_none()
            && let Some(viewer) = self.connection.account.as_deref().filter(|v| !v.is_empty())
        {
            let mine = |login: &str| login.eq_ignore_ascii_case(viewer);
            detail.viewer_did_author = Some(mine(&detail.author.login));
            detail.viewer_login = Some(viewer.to_owned());
            for comment in detail.comments.iter_mut().chain(&mut detail.reviews).chain(
                detail
                    .review_threads
                    .iter_mut()
                    .flatten()
                    .flat_map(|thread| &mut thread.comments),
            ) {
                comment.viewer_did_author = mine(&comment.author.login);
            }
        }
        for thread in detail.review_threads.iter_mut().flatten() {
            // Files without a line of their own still have a first line.
            if thread.diff_side.is_empty() {
                thread.diff_side = "RIGHT".into();
            }
        }
        Ok(detail)
    }

    async fn read_detail(&self, url: &str, refresh: bool) -> Read {
        let (url, target) = self.target(url)?;
        self.shared()
            .read(self.detail_key(&url), refresh, async {
                let detail = self.fetch(&url, &target).await?;
                serde_json::to_value(detail).map_err(|_| ChangeRequestError::Decode)
            })
            .await
    }

    fn detail_key(&self, url: &str) -> String {
        format!("{}:detail:{url}", self.connection.id)
    }

    /// The details for a watch, which asks again and again: everything is read
    /// only when the request's stamp says that something changed.
    pub(crate) async fn poll(&self, url: &str) -> Read {
        let (url, target) = self.target(url)?;
        let key = self.detail_key(&url);
        let poll = self.shared().poll(&key);
        // Watches of one request take turns and share the answer.
        let mut poll = poll.lock().await;
        if let Some(polled) = poll.as_ref()
            && let Some(last) = self.shared().last(&key).await
        {
            let running = last["ci"]["state"] == "pending";
            if polled.checked.elapsed() < self.api.pace(running) {
                return Ok(last);
            }
        }
        let checked = Instant::now();
        let stamp = self.api.stamp(&target).await?;
        if let Some(polled) = poll.as_mut()
            && polled.stamp == stamp
            && polled.read.elapsed() < REREAD
            // Asked again: a write may have dropped it meanwhile.
            && let Some(last) = self.shared().last(&key).await
        {
            polled.checked = checked;
            return Ok(last);
        }
        if poll.is_some() {
            self.shared().lock().remove(&key);
        }
        let read = self.read_detail(&url, true).await?;
        // The stamp is older than the read, so a change in between shows as a
        // difference next time.
        *poll = Some(Polled {
            checked,
            read: checked,
            stamp,
        });
        Ok(read)
    }

    /// As if the last poll was long enough ago for another.
    #[cfg(test)]
    pub(super) async fn due(&self, url: &str) {
        let poll = self.shared().poll(&self.detail_key(url));
        if let Some(polled) = poll.lock().await.as_mut() {
            polled.checked -= Duration::from_secs(5 * 60);
        }
    }

    /// Every cached read of this request is stale once a write was tried: it
    /// may have landed even when the answer was lost.
    pub(super) fn written(&self, url: &str) {
        self.shared().drop_reads(url);
        self.hosts.invalidate_watches();
    }

    fn refusal(&self, reason: String) -> String {
        if reason.is_empty() {
            format!("{} refused the change.", self.connection.name())
        } else {
            reason
        }
    }
}

#[async_trait]
impl CodeHost for Hosted {
    fn kind(&self) -> CodeHostKind {
        self.connection.kind
    }

    async fn summary(&self, url: &str, refresh: bool) -> Read {
        self.read_detail(url, refresh).await
    }

    async fn detail(
        &self,
        url: &str,
        refresh: bool,
        head: Option<&str>,
        base: Option<&str>,
    ) -> Read {
        let read = self.read_detail(url, refresh).await?;
        let known = |oid: Option<&str>, key: &str| oid.is_none_or(|oid| read[key] == oid);
        if known(head, "headRefOid") && known(base, "baseRefOid") {
            return Ok(read);
        }
        self.read_detail(url, true).await
    }

    async fn diff(&self, url: &str, refresh: bool, head: Option<&str>, base: Option<&str>) -> Read {
        let (url, target) = self.target(url)?;
        if [head, base]
            .into_iter()
            .flatten()
            .any(|oid| !valid_head_oid(oid))
        {
            return Err(ChangeRequestError::Decode);
        }
        let revisions = head.zip(base);
        let key = format!("{}:diff:{url}:{revisions:?}", self.connection.id);
        self.shared()
            .read(key, refresh, async {
                Ok(Value::String(self.api.diff(&target, revisions).await?))
            })
            .await
    }

    async fn commit_diff(&self, url: &str, oid: &str, refresh: bool) -> Read {
        let (url, target) = self.target(url)?;
        if !valid_head_oid(oid) {
            return Err(ChangeRequestError::Decode);
        }
        let key = format!("{}:commit:{url}:{oid}", self.connection.id);
        self.shared()
            .read(key, refresh, async {
                Ok(Value::String(
                    self.api.commit_diff(&target.repository, oid).await?,
                ))
            })
            .await
    }

    async fn watch(&self, url: &str) -> Result<Watch> {
        let (url, _) = self.target(url)?;
        let hosts = self.hosts.clone();
        Ok(self.shared().refresh.watch(format!("pr:{url}"), move || {
            let hosts = hosts.clone();
            let url = url.clone();
            async move {
                // Resolved for every read, so a new or removed sign-in counts.
                let host = hosts.hosted_url(&url).await.map_err(|e| e.to_string())?;
                let value = host
                    .poll(&url)
                    .await
                    .map_err(|error| host.describe(error))?;
                let detail: ChangeRequestDetail = serde_json::from_value(value.clone())
                    .map_err(|_| host.describe(ChangeRequestError::Decode))?;
                let active = detail
                    .activity_comments()
                    .map(|c| [&c.created_at, &c.submitted_at])
                    .flatten()
                    .filter_map(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
                    .map(|at| at.to_utc())
                    .max();
                let delay = crate::github_graphql::next_poll_interval(
                    &detail.state,
                    detail.ci.state,
                    active,
                    None,
                    chrono::Utc::now(),
                )
                .unwrap_or(Duration::from_secs(600))
                .max(host.api.pace(detail.ci.state == CiState::Pending));
                Ok((value, delay))
            }
        }))
    }

    async fn comment(&self, url: &str, body: &str) -> Result<ChangeRequestComment> {
        let (url, target) = self.target(url)?;
        if body.trim().is_empty() || body.len() > 60_000 {
            return Err(ChangeRequestError::Decode);
        }
        let posted = self.api.comment(&target, body).await;
        self.written(&url);
        let mut comment = posted?;
        comment.viewer_did_author = true;
        Ok(comment)
    }

    async fn update(
        &self,
        url: &str,
        update: ChangeRequestUpdate,
        head: Option<&str>,
    ) -> Result<Option<String>> {
        let (url, target) = self.target(url)?;
        if head.is_some_and(|head| !valid_head_oid(head)) {
            return Err(ChangeRequestError::Decode);
        }
        match &update {
            ChangeRequestUpdate::Edit { title, body }
                if title.trim().is_empty() || title.len() > 1024 || body.len() > 60_000 =>
            {
                return Err(ChangeRequestError::Decode);
            }
            ChangeRequestUpdate::AddReviewers { reviewers }
                if reviewers.is_empty()
                    || reviewers.len() > 15
                    || reviewers
                        .iter()
                        .any(|r| r.is_empty() || r.len() > 100 || r.contains(['"', '\\'])) =>
            {
                return Err(ChangeRequestError::Decode);
            }
            _ => {}
        }
        let result = self.api.update(&target, update, head).await;
        self.written(&url);
        match result {
            Ok(()) => Ok(None),
            Err(Failure::Refused(_, reason)) => Ok(Some(self.refusal(reason))),
            Err(failure) => Err(failure.into()),
        }
    }

    async fn list_page(
        &self,
        repository: &str,
        filter: ChangeRequestFilter,
        after: Option<&str>,
        refresh: bool,
        _cached: bool,
    ) -> Result<ChangeRequestPage> {
        let page = match after {
            None => 1,
            Some(cursor) => cursor
                .parse::<u32>()
                .ok()
                .filter(|page| (2..10_000).contains(page))
                .ok_or(ChangeRequestError::Decode)?,
        };
        let key = format!("{}:list:{repository}:{filter:?}:{page}", self.connection.id);
        let value = self
            .shared()
            .read(key, refresh, async {
                let listed = self.api.list(repository, filter, page).await?;
                let mut items = listed.items;
                for item in &mut items {
                    item.provider = self.connection.kind.id().into();
                    item.repository = format!("{}/{repository}", self.connection.address());
                    item.url = self.url(&Target {
                        repository: repository.to_owned(),
                        number: item.number,
                    });
                    if item.viewer_did_author.is_none()
                        && let Some(viewer) = &self.connection.account
                    {
                        item.viewer_did_author =
                            Some(item.author.login.eq_ignore_ascii_case(viewer));
                    }
                }
                serde_json::to_value(ChangeRequestPage {
                    items,
                    next_cursor: listed.more.then(|| (page + 1).to_string()),
                    total_count: listed.total,
                    fetched_at: Some(chrono::Utc::now()),
                    host: Some(self.connection.info()),
                })
                .map_err(|_| ChangeRequestError::Decode)
            })
            .await?;
        serde_json::from_value(value).map_err(|_| ChangeRequestError::Decode)
    }

    async fn find_for_branch(
        &self,
        source: &CheckoutSourceContext,
    ) -> Result<Option<ChangeRequestSummary>> {
        let remote = source
            .branch
            .remote_url
            .as_deref()
            .and_then(address::Remote::parse)
            .ok_or(ChangeRequestError::UnsupportedRepository)?;
        let repository = self
            .connection
            .repository(&remote)
            .ok_or(ChangeRequestError::UnsupportedRepository)?;
        let branch = &source.branch.head_branch;
        let (found, default_branch) = self.api.find(&repository, branch).await?;
        let trunk = source.default_branch.as_deref().unwrap_or(&default_branch) == branch;
        let open = |found: &&Found| found.summary.state == ChangeRequestState::Open;
        // A finished request still belongs to its branch, except on the trunk,
        // where it was a one-off merge out of it.
        let found = found
            .iter()
            .find(open)
            .or_else(|| found.first().filter(|_| !trunk));
        Ok(found.map(|found| ChangeRequestSummary {
            provider: self.connection.kind.id().into(),
            url: self.url(&found.target),
            ..found.summary.clone()
        }))
    }

    async fn create(
        &self,
        request: NewPullRequest<'_>,
    ) -> Result<std::result::Result<String, String>> {
        if request.title.trim().is_empty()
            || request.title.chars().count() > 255
            || request.body.len() > 60_000
            || !valid_head_oid(request.head_sha)
            || request.head_branch.is_empty()
            || request.head_branch.len() > 255
            || request.base.len() > 255
            // It becomes part of the address that is asked.
            || request
                .base_repository
                .is_some_and(|name| !address::valid_source_repository(name))
            || [
                request.title,
                request.body,
                request.base,
                request.head_branch,
            ]
            .iter()
            .any(|text| text.contains('\0'))
        {
            return Err(ChangeRequestError::Decode);
        }
        let created = self.api.create(&request).await;
        // Lookups for this branch and the board both missed it until now.
        self.shared().clear();
        self.hosts.invalidate_watches();
        match created {
            Ok(target) => Ok(Ok(self.url(&target))),
            Err(Failure::Refused(status, reason)) if status != 404 && !reason.is_empty() => {
                Ok(Err(reason))
            }
            Err(failure) => Err(failure.into()),
        }
    }

    async fn fresh_summary(&self, url: &str) -> Result<ChangeRequestDetail> {
        let (url, target) = self.target(url)?;
        self.fetch(&url, &target).await
    }

    async fn review_threads(&self, url: &str) -> Result<Vec<ChangeRequestReviewThread>> {
        let detail: ChangeRequestDetail = serde_json::from_value(self.poll(url).await?)
            .map_err(|_| ChangeRequestError::Decode)?;
        Ok(detail.review_threads.unwrap_or_default())
    }

    async fn failure_logs(&self, detail: &ChangeRequestDetail) -> Result<String> {
        let (_, target) = self.target(&detail.url)?;
        let mut logs = String::new();
        let failed = detail
            .status_check_rollup
            .iter()
            .filter(|check| check_failed(&check_status(check)));
        for check in failed.take(8) {
            let name = if check.name.is_empty() {
                &check.context
            } else {
                &check.name
            };
            logs.push_str(&format!("\nCheck: {name}\n"));
            match self.api.log(&target, check).await {
                Ok(Some(log)) => logs.push_str(tail(&log, JOB_LOG_LIMIT)),
                Ok(None) => logs.push_str(
                    "No log is available here; inspect this check's provider manually.\n",
                ),
                Err(Failure::Error(
                    error @ (ChangeRequestError::Authentication | ChangeRequestError::RateLimited),
                )) => return Err(error),
                Err(_) => logs.push_str("Logs unavailable for this failed check.\n"),
            }
            if logs.len() >= LOG_LIMIT {
                break;
            }
        }
        Ok(logs)
    }

    fn describe(&self, error: ChangeRequestError) -> String {
        let info = self.connection.info();
        let name = &info.name;
        match error {
            ChangeRequestError::Authentication => match self.connection.tool() {
                Some((tool, sign_in)) => {
                    format!("{name} refused {tool}'s sign-in. Run {sign_in} again.")
                }
                None => format!(
                    "{name} refused this sign-in. Check the token's access, or connect again in Settings → Pull requests."
                ),
            },
            ChangeRequestError::NotConnected => {
                format!("{name} isn't connected. Connect it in Settings → Pull requests.")
            }
            ChangeRequestError::RateLimited => {
                format!("{name} is limiting requests. Try again in a few minutes.")
            }
            ChangeRequestError::Timeout => format!("{name} didn't respond in time."),
            ChangeRequestError::Decode => format!("{name} returned an invalid response."),
            ChangeRequestError::RepositoryUnavailable => format!(
                "{name} has no such repository or {}, or this sign-in can't see it.",
                info.noun
            ),
            _ => format!("{name} request failed."),
        }
    }
}

/// A failing job explains itself at the end of its log.
fn tail(log: &str, limit: usize) -> &str {
    let mut start = log.len().saturating_sub(limit);
    while !log.is_char_boundary(start) {
        start += 1;
    }
    &log[start..]
}

/// The connection with the account its token belongs to, or why it can't be
/// used, in words that never include the token.
pub(super) async fn verified(
    hosts: &CodeHosts,
    connection: Connection,
) -> std::result::Result<Connection, String> {
    let name = connection.name();
    let host = Hosted::new(hosts, connection.clone());
    match host.api.viewer().await {
        Ok(account) => {
            let mut connection = connection;
            connection.account = (!account.is_empty()).then_some(account);
            connection.forgejo = connection.forgejo || host.api.is_forgejo().await;
            Ok(connection)
        }
        Err(
            Failure::Error(ChangeRequestError::Authentication)
            | Failure::Refused(401 | 403, _)
            // A redirect to a sign-in page.
            | Failure::Elsewhere(_),
        ) => Err(format!(
            "{name} didn't accept this token. Check that it's complete, hasn't expired and has the access listed here."
        )),
        Err(Failure::Error(ChangeRequestError::RateLimited)) => {
            Err(host.describe(ChangeRequestError::RateLimited))
        }
        Err(Failure::Error(ChangeRequestError::Timeout)) => {
            Err(host.describe(ChangeRequestError::Timeout))
        }
        Err(_) => Err(format!(
            "No {} server answered at {}. Check the address.",
            // Which of the two it would have been isn't known yet.
            if name == "Gitea" { "Gitea or Forgejo" } else { name },
            connection.address()
        )),
    }
}

// Reading answers. A missing or differently typed field is empty: hosts leave
// fields out across versions, and one of them must not hide the rest.

pub(super) fn string(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

pub(super) fn time(value: &Value) -> chrono::DateTime<chrono::Utc> {
    value
        .as_str()
        .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
        .map(|at| at.to_utc())
        .unwrap_or_default()
}

/// These fields of one object, for a stamp.
pub(super) fn picked(value: &Value, fields: &[&str]) -> Value {
    fields.iter().map(|field| value[*field].clone()).collect()
}

/// These fields of every object in a list, for a stamp.
pub(super) fn each(list: &Value, fields: &[&str]) -> Value {
    list.as_array()
        .into_iter()
        .flatten()
        .map(|value| picked(value, fields))
        .collect()
}

/// A part some servers, plans or tokens don't offer. Failures that say nothing
/// about the part itself still fail the read.
pub(super) fn optional<T>(
    result: std::result::Result<T, Failure>,
) -> std::result::Result<Option<T>, Failure> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(Failure::Refused(..)) => Ok(None),
        Err(failure) => Err(failure),
    }
}

pub(super) fn refused(reason: impl Into<String>) -> Failure {
    Failure::Refused(422, reason.into())
}

pub(super) fn not_pushed(name: &str) -> Failure {
    refused(format!(
        "The branch on {name} isn't at your latest commit. Push it, then try again."
    ))
}

/// The merge methods a repository allows, as its own setting names them. All of
/// them when it doesn't say.
pub(super) fn allowing(
    kind: CodeHostKind,
    allowed: impl Fn(ChangeRequestMergeMethod) -> bool,
) -> CodeHostInfo {
    let mut info = kind.info();
    let all = info.merge_methods.clone();
    info.merge_methods.retain(|method| allowed(*method));
    if info.merge_methods.is_empty() {
        info.merge_methods = all;
    }
    info
}

pub(super) const HEAD_MOVED: &str =
    "New commits were pushed since you last looked. Refresh, then merge again.";

/// Removes a title's draft marker.
pub(super) fn undrafted<'a>(title: &'a str, markers: &[&str]) -> &'a str {
    let mut title = title.trim();
    while let Some(marker) = markers.iter().find(|marker| {
        title
            .get(..marker.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(marker))
    }) {
        title = title[marker.len()..].trim_start();
    }
    title
}

/// Added and removed lines of one file's hunks.
pub(super) fn count_lines(diff: &str) -> (u64, u64) {
    let hunks = diff.find("@@").map_or("", |at| &diff[at..]);
    let count = |mark: char| hunks.lines().filter(|line| line.starts_with(mark)).count() as u64;
    (count('+'), count('-'))
}
