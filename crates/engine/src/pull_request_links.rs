//! Pull requests owned by this engine's chats.
//!
//! The cloud records which chat owns each pull request and turns GitHub
//! webhooks for it into inbox events. This engine claims pull requests for
//! its chats (when one opens a pull request or pushes to its branch), and
//! delivers inbox events into the owning chat as soon as the account feed's
//! `pull-request` hint arrives. It reads the inbox on a timer only while the
//! feed is down.
//!
//! Delivery is idempotent: event ids are remembered before they are
//! acknowledged, so a crash in between never delivers an event twice.

use crate::chat_runtime::{Delivery, Wake, key};
use crate::cloud::identity::CloudIdentity as Auth;
use crate::{ChatRuntime, DocHost, SessionsEngine, WorkspaceHost};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};
use tokio::sync::{Notify, watch};
use zuse_doc::SessionMessageEntry;
use zuse_model::{MessagePart, MessageRole};
use zuse_protocol::methods;
use zuse_protocol::pull_request_links::{
    ClaimSource, EventAction, EventPolicy, FEED_KIND, InboxEvent, OwnedPullRequest,
    PullRequestEventKind, PullRequestMention, WAKE_INSTRUCTION, activity_text, summary,
};
use zuse_protocol::slack::MessageSource;

/// Comments and reviews that arrive together are delivered as one message
/// once none has arrived for this long.
const FEEDBACK_QUIET: Duration = Duration::from_secs(20);
/// Inbox reads while the account feed is down.
const FALLBACK_EVERY: Duration = Duration::from_secs(60);
/// Merges, closes and reopens only wake a chat someone wrote in this recently.
const STATE_CHANGE_RECENCY: Duration = Duration::from_secs(3 * 24 * 60 * 60);
/// How often a running turn's transcript is checked for pull requests it opened.
const MID_TURN_SCAN: Duration = Duration::from_secs(15);
/// Delivered event ids remembered for idempotency.
const DELIVERED_LIMIT: usize = 2000;

#[derive(Clone)]
pub struct PullRequestLinks {
    inner: Arc<Inner>,
}

struct Inner {
    path: PathBuf,
    state: Mutex<State>,
    workspace: WorkspaceHost,
    docs: DocHost,
    chats: ChatRuntime,
    sessions: SessionsEngine,
    pr_watches: crate::pr_watch::PrWatches,
    auth: Mutex<Option<Auth>>,
    updates: watch::Sender<Vec<OwnedPullRequest>>,
    wake: Arc<Notify>,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    follow: OnceLock<()>,
    /// When each pending feedback event was first seen here.
    seen: Mutex<HashMap<String, Instant>>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct State {
    #[serde(default)]
    owned: Vec<OwnedPullRequest>,
    #[serde(default)]
    delivered: VecDeque<String>,
}

fn chat_key(chat: &str) -> String {
    format!("chat:{chat}")
}

pub fn handles(method: &str) -> bool {
    matches!(
        method,
        methods::CLAIM_PULL_REQUEST
            | methods::RELEASE_PULL_REQUEST
            | methods::SET_PULL_REQUEST_POLICY
    )
}

/// A pull request Zuse Cloud opened, and what its opener should know.
pub struct CreatedPullRequest {
    pub url: String,
    pub note: Option<String>,
}

impl PullRequestLinks {
    pub fn new(
        store_root: &std::path::Path,
        workspace: WorkspaceHost,
        docs: DocHost,
        chats: ChatRuntime,
        sessions: SessionsEngine,
        pr_watches: crate::pr_watch::PrWatches,
    ) -> Self {
        let path = store_root.join("pull-request-links.json");
        let state: State = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let (updates, _) = watch::channel(state.owned.clone());
        let links = Self {
            inner: Arc::new(Inner {
                path,
                state: Mutex::new(state),
                workspace,
                docs,
                chats,
                sessions,
                pr_watches,
                auth: Mutex::new(None),
                updates,
                wake: Arc::new(Notify::new()),
                task: Mutex::new(None),
                follow: OnceLock::new(),
                seen: Mutex::new(HashMap::new()),
            }),
        };
        let weak = Arc::downgrade(&links.inner);
        links
            .inner
            .pr_watches
            .set_linked(Arc::new(move |chat: &str, url: &str| {
                let inner = weak.upgrade()?;
                let state = lock(&inner.state);
                state
                    .owned
                    .iter()
                    .find(|pr| {
                        pr.chat_id() == Some(chat)
                            && pr.workspace_id.is_none()
                            && pr.state == "open"
                            && same_pull_request(url, &pr.repository, pr.number)
                    })
                    .map(|pr| pr.policy.clone())
            }));
        links
    }

    /// Act for this account: (re)start the feed reader and the turn follower.
    pub fn attach(&self, auth: Auth) {
        *lock(&self.inner.auth) = Some(auth);
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let mut task = lock(&self.inner.task);
        if let Some(old) = task.take() {
            old.abort();
        }
        *task = Some(runtime.spawn(Self::run(
            Arc::downgrade(&self.inner),
            self.inner.wake.clone(),
        )));
        drop(task);
        if self.inner.follow.set(()).is_ok() {
            runtime.spawn(Self::follow_turns(
                Arc::downgrade(&self.inner),
                self.inner.sessions.watch_sessions(),
            ));
        }
    }

    pub async fn shutdown(&self) {
        let task = lock(&self.inner.task).take();
        if let Some(task) = task {
            task.abort();
            let _ = task.await;
        }
    }

    /// Owned pull requests, optionally only `chat`'s, as they change.
    pub fn subscribe(&self) -> watch::Receiver<Vec<OwnedPullRequest>> {
        self.inner.updates.subscribe()
    }

    pub fn owned(&self, chat: Option<&str>) -> Vec<OwnedPullRequest> {
        let state = lock(&self.inner.state);
        state
            .owned
            .iter()
            .filter(|pr| chat.is_none_or(|chat| pr.chat_id() == Some(chat)))
            .cloned()
            .collect()
    }

    fn auth(&self) -> Result<Auth> {
        lock(&self.inner.auth)
            .clone()
            .filter(|auth| auth.state().is_signed_in())
            .context("Sign in to Zuse Cloud to link pull requests.")
    }

    pub async fn handle(&self, method: &str, params: Value) -> Result<Value> {
        let chat = params["chatId"]
            .as_str()
            .filter(|id| !id.is_empty() && id.len() <= 200)
            .context("Choose a chat.")?
            .to_owned();
        let (repository, number) = match params["url"].as_str() {
            Some(url) => {
                let (repository, number) = zuse_protocol::pull_request_links::parse_url(url)
                    .context("That isn't a GitHub pull request link.")?;
                (repository, Some(number))
            }
            None => (
                params["repository"]
                    .as_str()
                    .context("Choose a pull request.")?
                    .to_owned(),
                params["number"].as_u64(),
            ),
        };
        match method {
            methods::CLAIM_PULL_REQUEST => {
                let source = params["source"]
                    .as_str()
                    .and_then(ClaimSource::parse)
                    .unwrap_or(ClaimSource::Manual);
                let branch = params["branch"].as_str().map(str::to_owned);
                // Cloud chats are hosted by their cloud computer, not here.
                let workspace = params["workspaceId"]
                    .as_str()
                    .filter(|w| !w.is_empty() && w.len() <= 200);
                let owned = match workspace {
                    Some(workspace) => {
                        self.claim_hosted(&chat, workspace, &repository, number, source)
                            .await?
                    }
                    None => {
                        self.claim(&chat, &repository, number, branch, source)
                            .await?
                    }
                };
                Ok(json!({ "pullRequest": owned }))
            }
            methods::RELEASE_PULL_REQUEST => {
                let number = number.context("Choose a pull request.")?;
                self.request(
                    reqwest::Method::POST,
                    &["release"],
                    Some(json!({"chatKey": chat_key(&chat), "repository": repository, "number": number})),
                )
                .await?;
                self.inner.wake.notify_one();
                Ok(json!({ "released": true }))
            }
            methods::SET_PULL_REQUEST_POLICY => {
                let number = number.context("Choose a pull request.")?;
                let policy: EventPolicy = serde_json::from_value(params["policy"].clone())
                    .context("Invalid event settings.")?;
                let value = self
                    .request(
                        reqwest::Method::POST,
                        &["policy"],
                        Some(json!({"chatKey": chat_key(&chat), "repository": repository, "number": number, "policy": policy})),
                    )
                    .await?;
                self.inner.wake.notify_one();
                Ok(value)
            }
            _ => anyhow::bail!("Unknown pull request operation."),
        }
    }

    /// Make `chat` own a pull request: by number, or the open pull request
    /// whose head is `branch`.
    pub async fn claim(
        &self,
        chat: &str,
        repository: &str,
        number: Option<u64>,
        branch: Option<String>,
        source: ClaimSource,
    ) -> Result<OwnedPullRequest> {
        anyhow::ensure!(
            self.inner.workspace.chat(chat)?.is_some(),
            "This chat is not on this computer."
        );
        let value = self
            .request(
                reqwest::Method::POST,
                &["claim"],
                Some(json!({
                    "chatKey": chat_key(chat),
                    "repository": repository,
                    "number": number,
                    "branch": branch,
                    "source": source,
                })),
            )
            .await?;
        let owned: OwnedPullRequest = serde_json::from_value(value["pullRequest"].clone())?;
        self.remember(owned.clone());
        // The host's auto-fix default decides whether the chat follows
        // through on it; an existing watch keeps its setting.
        if owned.state == "open"
            && let Err(error) =
                self.inner
                    .pr_watches
                    .adopt(chat, &owned.url, source == ClaimSource::Created)
        {
            tracing::debug!(%error, "claimed pull request not watched");
        }
        self.inner.wake.notify_one();
        Ok(owned)
    }

    /// Link a cloud chat (hosted by cloud computer `workspace`).
    async fn claim_hosted(
        &self,
        chat: &str,
        workspace: &str,
        repository: &str,
        number: Option<u64>,
        source: ClaimSource,
    ) -> Result<OwnedPullRequest> {
        let value = self
            .request(
                reqwest::Method::POST,
                &["claim"],
                Some(json!({
                    "chatKey": chat_key(chat),
                    "repository": repository,
                    "number": number.context("Choose a pull request.")?,
                    "source": source,
                    "workspaceId": workspace,
                })),
            )
            .await?;
        let owned: OwnedPullRequest = serde_json::from_value(value["pullRequest"].clone())?;
        self.remember(owned.clone());
        Ok(owned)
    }

    /// Try to open a same-repository pull request through Zuse Cloud's GitHub App
    /// (`POST /v1/cloud/github/pull-requests`). Returns `Some(url)` on success, or
    /// `None` if Zuse Cloud / GitHub App isn't connected for this repo so the caller
    /// can fall back seamlessly to direct GitHub HTTP / `gh`.
    pub async fn try_create_pull_request(
        &self,
        repository: &str,
        title: &str,
        head: &str,
        base: &str,
        body: &str,
        draft: bool,
    ) -> Option<CreatedPullRequest> {
        let value = self
            .request(
                reqwest::Method::POST,
                &[],
                Some(json!({
                    "repository": repository,
                    "title": title,
                    "head": head,
                    "base": base,
                    "body": body,
                    "draft": draft,
                })),
            )
            .await
            .ok()?;
        let url = value["url"]
            .as_str()
            .and_then(|u| crate::source_control::validated_pull_request_url(u).ok())?;
        Some(CreatedPullRequest {
            url,
            note: value["appRefusal"].is_string().then(|| {
                "Opened as you: Zuse's GitHub App has no access to this repository.".to_owned()
            }),
        })
    }

    async fn request(
        &self,
        verb: reqwest::Method,
        path: &[&str],
        body: Option<Value>,
    ) -> Result<Value> {
        let auth = self.auth()?;
        let mut full = vec!["v1", "cloud", "github", "pull-requests"];
        full.extend_from_slice(path);
        crate::cloud::account_request(
            &auth,
            verb,
            &full,
            body,
            "Sign in to Zuse Cloud to link pull requests.",
        )
        .await
    }

    fn remember(&self, owned: OwnedPullRequest) {
        let mut state = lock(&self.inner.state);
        state.owned.retain(|pr| {
            !(pr.repository.eq_ignore_ascii_case(&owned.repository) && pr.number == owned.number)
        });
        state.owned.insert(0, owned);
        self.publish(&state);
        self.save(&state);
    }

    fn publish(&self, state: &State) {
        self.inner.updates.send_if_modified(|current| {
            if *current == state.owned {
                return false;
            }
            *current = state.owned.clone();
            true
        });
    }

    fn save(&self, state: &State) {
        let Ok(bytes) = serde_json::to_vec_pretty(state) else {
            return;
        };
        let temp = self.inner.path.with_extension("json.tmp");
        if std::fs::write(&temp, bytes)
            .and_then(|()| std::fs::rename(&temp, &self.inner.path))
            .is_err()
        {
            tracing::warn!("pull request links could not be saved");
        }
    }

    async fn run(inner: Weak<Inner>, wake: Arc<Notify>) {
        let auth = match inner.upgrade() {
            Some(inner) => lock(&inner.auth).clone(),
            None => return,
        };
        let Some(auth) = auth else { return };
        // The feed is what tells us to read; it reconnects by itself.
        let mut feed: Option<crate::cloud::AccountFeed> = None;
        let mut next: Option<tokio::time::Instant> = Some(tokio::time::Instant::now());
        let mut changes = auth.watch_state();
        loop {
            // A workspace switched away from keeps no feed and reads nothing
            // until it is selected again; held feedback waits on the server.
            if !auth.in_foreground() {
                feed = None;
                changes.mark_seen();
                if !auth.in_foreground() {
                    tokio::select! {
                        changed = changes.changed() => if changed.is_err() { break },
                        _ = wake.notified() => {},
                    }
                    continue;
                }
                next = Some(tokio::time::Instant::now());
            }
            if feed.is_none() {
                feed = crate::cloud::account_feed(&auth).ok();
            }
            let live = feed.as_ref().is_some_and(|f| *f.live.borrow());
            let fallback = tokio::time::Instant::now() + FALLBACK_EVERY;
            let deadline = match next {
                Some(at) if !live => at.min(fallback),
                Some(at) => at,
                None if !live => fallback,
                None => tokio::time::Instant::now() + Duration::from_secs(24 * 60 * 60),
            };
            let woke = match feed.as_mut() {
                Some(crate::cloud::AccountFeed { frames, live, .. }) => tokio::select! {
                    _ = tokio::time::sleep_until(deadline) => Woke::Read,
                    _ = wake.notified() => Woke::Read,
                    // Re-check the foreground (switching workspace) at the loop top.
                    _ = changes.changed() => Woke::Idle,
                    frame = frames.recv() => match frame {
                        Ok(frame) if refresh_hint(&frame) => Woke::Read,
                        Ok(_) => Woke::Idle,
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => Woke::Read,
                        Err(_) => Woke::Lost,
                    },
                    // Reconnected: anything sent while it was down was missed.
                    changed = live.changed() => match changed {
                        Ok(()) if *live.borrow() => Woke::Read,
                        Ok(()) => Woke::Idle,
                        Err(_) => Woke::Lost,
                    },
                },
                None => tokio::select! {
                    _ = tokio::time::sleep_until(deadline) => Woke::Read,
                    _ = wake.notified() => Woke::Read,
                },
            };
            let read = match woke {
                Woke::Read => true,
                Woke::Idle => false,
                Woke::Lost => {
                    feed = None;
                    true
                }
            };
            if !read {
                continue;
            }
            let Some(inner) = inner.upgrade() else { break };
            let this = Self { inner };
            if !auth.state().is_signed_in() {
                next = None;
                continue;
            }
            next = match this.sync().await {
                Ok(due) => due.map(|after| tokio::time::Instant::now() + after),
                Err(error) => {
                    tracing::debug!(%error, "pull request links deferred");
                    Some(tokio::time::Instant::now() + FALLBACK_EVERY)
                }
            };
        }
    }

    /// Refresh owned pull requests, then deliver what is due. Returns how
    /// long until held feedback is due, if any is held.
    async fn sync(&self) -> Result<Option<Duration>> {
        let value = self.request(reqwest::Method::GET, &["owned"], None).await?;
        // An entry a newer server added that this app can't read is skipped
        // (and an event stays unacknowledged for an app that can), never
        // the whole sync.
        let owned: Vec<OwnedPullRequest> = known(&value["pullRequests"])?;
        {
            let mut state = lock(&self.inner.state);
            if state.owned != owned {
                state.owned = owned;
                self.publish(&state);
                self.save(&state);
            }
        }
        let value = self.request(reqwest::Method::GET, &["inbox"], None).await?;
        let events: Vec<InboxEvent> = known(&value["events"])?;
        let plan = self.plan(events, Instant::now());
        let mut handled = plan.skip;
        for (chat, batch) in plan.deliver {
            match self.deliver(&chat, &batch) {
                Ok(()) => {
                    for event in batch.iter().filter(|e| e.kind.is_feedback()) {
                        let pr = format!(
                            "https://github.com/{}/pull/{}",
                            event.repository, event.number
                        );
                        self.inner.pr_watches.note_feedback(&chat, &pr, &event.url);
                    }
                    let mut state = lock(&self.inner.state);
                    for event in &batch {
                        state.delivered.push_back(event.event_id.clone());
                    }
                    while state.delivered.len() > DELIVERED_LIMIT {
                        state.delivered.pop_front();
                    }
                    self.save(&state);
                    handled.extend(batch.iter().map(|e| e.sequence));
                }
                Err(error) => {
                    tracing::warn!(%error, "pull request activity could not be delivered")
                }
            }
        }
        if !handled.is_empty() {
            lock(&self.inner.seen).retain(|_, at| at.elapsed() < Duration::from_secs(3600));
            self.request(
                reqwest::Method::POST,
                &["inbox", "ack"],
                Some(json!({ "sequences": handled })),
            )
            .await?;
        }
        if let Err(error) = self.start_mentioned().await {
            tracing::debug!(%error, "pull request mentions deferred");
        }
        Ok(plan.due)
    }

    /// Zuse mentioned on a pull request no chat owns: start a chat for it in a
    /// project on this computer with that repository, link it, and hand it
    /// the request. Mentions with no matching project here stay for an
    /// engine that has one.
    async fn start_mentioned(&self) -> Result<()> {
        let value = self
            .request(reqwest::Method::GET, &["mentions"], None)
            .await?;
        let mentions: Vec<PullRequestMention> = known(&value["mentions"])?;
        if mentions.is_empty() {
            return Ok(());
        }
        let device = self.inner.docs.device_id().to_owned();
        let spaces: Vec<_> = self
            .inner
            .workspace
            .watch_spaces()
            .borrow()
            .iter()
            .filter(|s| s.device_id == device && s.git_detected)
            .cloned()
            .collect();
        let mut repositories: HashMap<String, Option<String>> = HashMap::new();
        let mut handled = Vec::new();
        for mention in mentions {
            let mut space = None;
            for candidate in &spaces {
                if !repositories.contains_key(&candidate.id) {
                    let repo = origin_repository(&candidate.path).await.ok();
                    repositories.insert(candidate.id.clone(), repo);
                }
                if repositories[&candidate.id]
                    .as_deref()
                    .is_some_and(|r| r.eq_ignore_ascii_case(&mention.repository))
                {
                    space = Some(candidate.clone());
                    break;
                }
            }
            let Some(space) = space else { continue };
            let chat = format!("github-{}", key(&[&mention.event_id]));
            match self.start_mention_chat(&chat, &space, &mention).await {
                Ok(()) => handled.push(mention.sequence),
                Err(error) => tracing::warn!(%error, "pull request mention could not start a chat"),
            }
        }
        if !handled.is_empty() {
            self.request(
                reqwest::Method::POST,
                &["mentions", "ack"],
                Some(json!({ "sequences": handled })),
            )
            .await?;
        }
        Ok(())
    }

    async fn start_mention_chat(
        &self,
        chat: &str,
        space: &zuse_protocol::Space,
        mention: &PullRequestMention,
    ) -> Result<()> {
        // The project's latest agent and model, so the chat runs like the others.
        let config = self
            .inner
            .workspace
            .read_chats()?
            .into_iter()
            .filter(|c| c.space_id.as_deref() == Some(space.id.as_str()) && c.config.is_some())
            .max_by_key(|c| c.last_message_at.unwrap_or(c.created_at))
            .and_then(|c| c.config);
        self.inner
            .workspace
            .create_chat(chat, Some(&space.id), None, config, None)?;
        let title = if mention.title.is_empty() {
            format!("#{}", mention.number)
        } else {
            format!("#{} {}", mention.number, mention.title)
        };
        let _ = self
            .inner
            .workspace
            .rename_chat(chat, &title.chars().take(120).collect::<String>());
        self.claim(
            chat,
            &mention.repository,
            Some(mention.number),
            None,
            ClaimSource::Manual,
        )
        .await?;
        let event = InboxEvent {
            sequence: mention.sequence,
            chat_key: chat_key(chat),
            event_id: format!("mention:{}", mention.event_id),
            repository: mention.repository.clone(),
            number: mention.number,
            kind: mention.kind,
            action: EventAction::Wake,
            url: mention.comment_url.clone(),
            author: mention.author.clone(),
            body: mention.body.clone(),
            location: mention.location.clone(),
            created_at: mention.created_at,
        };
        let checkout = match &mention.head_ref {
            Some(branch) => format!(
                "You were asked on GitHub to help with this pull request (branch `{branch}`). Check it out first with `gh pr checkout {}`.",
                mention.number
            ),
            None => format!(
                "You were asked on GitHub to help with this pull request. Check it out first with `gh pr checkout {}`.",
                mention.number
            ),
        };
        self.inner
            .chats
            .deliver(chat, delivery(chat, &[event], Some(&checkout), true))?;
        Ok(())
    }

    /// Split inbox events into what to deliver now (per chat), what to
    /// acknowledge without delivering, and when held feedback is due.
    fn plan(&self, events: Vec<InboxEvent>, now: Instant) -> Plan {
        let delivered: HashSet<String> =
            lock(&self.inner.state).delivered.iter().cloned().collect();
        let watches = self.inner.pr_watches.subscribe().borrow().clone();
        let mut seen = lock(&self.inner.seen);
        let mut plan = Plan::default();
        let mut by_chat: BTreeMap<String, Vec<InboxEvent>> = BTreeMap::new();
        for event in events {
            let Some(chat) = event.chat_key.strip_prefix("chat:").map(str::to_owned) else {
                continue;
            };
            // Another computer's chat: leave it for that engine.
            if !self.inner.workspace.chat(&chat).ok().flatten().is_some() {
                continue;
            }
            let mut event = event;
            // The PR watch alone starts turns for failing checks and
            // conflicts, with its budget and checkout checks. While auto-fix
            // is off they are only noted.
            if matches!(
                event.kind,
                PullRequestEventKind::ChecksFailed | PullRequestEventKind::Conflict
            ) && event.action == EventAction::Wake
                && let Some(watch) = watches.iter().find(|w| {
                    w.chat_id == chat && same_pull_request(&w.url, &event.repository, event.number)
                })
            {
                event.action = if watch.enabled && watch.auto_fix {
                    EventAction::Ignore
                } else {
                    EventAction::Context
                };
            }
            if event.kind.is_feedback() && self.inner.pr_watches.sent_feedback(&chat, &event.url) {
                event.action = EventAction::Ignore;
            }
            // Delivered before a crash.
            if delivered.contains(&event.event_id) || event.action == EventAction::Ignore {
                plan.skip.push(event.sequence);
                continue;
            }
            seen.entry(event.event_id.clone()).or_insert(now);
            by_chat.entry(chat).or_default().push(event);
        }
        for (chat, events) in by_chat {
            // Feedback waits until it has been quiet for a moment.
            let latest = events
                .iter()
                .filter(|e| e.kind.is_feedback())
                .filter_map(|e| seen.get(&e.event_id).copied())
                .max();
            let hold =
                latest.and_then(|at| FEEDBACK_QUIET.checked_sub(now.saturating_duration_since(at)));
            let (ready, held): (Vec<_>, Vec<_>) = events
                .into_iter()
                .partition(|e| !(hold.is_some() && e.kind.is_feedback()));
            if let Some(wait) = hold.filter(|_| !held.is_empty()) {
                plan.due = Some(plan.due.map_or(wait, |d: Duration| d.min(wait)));
            }
            if !ready.is_empty() {
                plan.deliver.push((chat, ready));
            }
        }
        plan
    }

    /// Put `events` into `chat`: one message, which starts a turn unless the
    /// activity is only context.
    fn deliver(&self, chat: &str, events: &[InboxEvent]) -> Result<()> {
        self.inner
            .chats
            .deliver(chat, delivery(chat, events, None, false))?;
        Ok(())
    }

    /// Claim pull requests a chat opens: while its turn runs (a long turn can
    /// open several), and again once it ends, when a push to a branch with a
    /// pull request also counts.
    async fn follow_turns(
        inner: Weak<Inner>,
        mut statuses: watch::Receiver<Vec<zuse_protocol::Session>>,
    ) {
        let mut seen: HashMap<String, Option<String>> = statuses
            .borrow_and_update()
            .iter()
            .map(|s| (s.chat_id.clone(), s.last_completed_turn.clone()))
            .collect();
        // Mid-turn claims already tried, so a failing one is retried at turn
        // end rather than on every scan.
        let mut tried: HashSet<(String, String)> = HashSet::new();
        let mut scan = tokio::time::interval(MID_TURN_SCAN);
        scan.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            let ticked = tokio::select! {
                changed = statuses.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    false
                }
                _ = scan.tick() => true,
            };
            let (completed, working): (Vec<String>, Vec<String>) = {
                let sessions = statuses.borrow_and_update();
                let completed = sessions
                    .iter()
                    .filter(|s| {
                        s.last_completed_turn.is_some()
                            && seen.insert(s.chat_id.clone(), s.last_completed_turn.clone())
                                != Some(s.last_completed_turn.clone())
                    })
                    .map(|s| s.chat_id.clone())
                    .collect();
                let working = if ticked {
                    sessions
                        .iter()
                        .filter(|s| s.status == zuse_protocol::SessionStatus::Working)
                        .map(|s| s.chat_id.clone())
                        .collect()
                } else {
                    Vec::new()
                };
                (completed, working)
            };
            let Some(inner) = inner.upgrade() else { return };
            let this = Self { inner };
            if this.auth().is_err() {
                continue;
            }
            for chat in completed {
                tried.retain(|(c, _)| *c != chat);
                if let Err(error) = this.claim_from_turn(&chat).await {
                    tracing::debug!(%error, "pull request not claimed");
                }
            }
            for chat in working {
                // Another computer's chat: its engine claims for it.
                if !this.inner.workspace.chat(&chat).ok().flatten().is_some() {
                    continue;
                }
                if let Err(error) = this.claim_opened(&chat, Some(&mut tried)).await {
                    tracing::debug!(%error, "pull request not claimed mid-turn");
                }
            }
        }
    }

    /// Claim each pull request the chat's latest turn opened that it does not
    /// own yet. Returns whether the turn opened any. With `tried`, skips (and
    /// records) ones already attempted.
    async fn claim_opened(
        &self,
        chat: &str,
        mut tried: Option<&mut HashSet<(String, String)>>,
    ) -> Result<bool> {
        let entries = self.inner.docs.chat_entries(chat)?;
        let urls = crate::pr_watch::opened_pull_requests(&entries);
        let mut failure = None;
        for url in &urls {
            let Some((repository, number)) = zuse_protocol::pull_request_links::parse_url(url)
            else {
                continue;
            };
            let owned = lock(&self.inner.state).owned.iter().any(|pr| {
                pr.chat_id() == Some(chat)
                    && pr.repository.eq_ignore_ascii_case(&repository)
                    && pr.number == number
            });
            if owned {
                continue;
            }
            if let Some(tried) = tried.as_deref_mut()
                && !tried.insert((chat.to_owned(), url.clone()))
            {
                continue;
            }
            if let Err(error) = self
                .claim(chat, &repository, Some(number), None, ClaimSource::Created)
                .await
            {
                failure = Some(error);
            }
        }
        match failure {
            Some(error) => Err(error),
            None => Ok(!urls.is_empty()),
        }
    }

    async fn claim_from_turn(&self, chat: &str) -> Result<()> {
        if self.claim_opened(chat, None).await? {
            return Ok(());
        }
        let entries = self.inner.docs.chat_entries(chat)?;
        if !pushed(&entries) {
            return Ok(());
        }
        let row = self.inner.workspace.chat(chat)?.context("chat is gone")?;
        let cwd = row.cwd.context("chat has no checkout")?;
        let (repository, branch) = checkout_branch(&cwd).await?;
        match self
            .claim(chat, &repository, None, Some(branch), ClaimSource::Pushed)
            .await
        {
            // A pushed branch with no pull request yet is not an error.
            Err(error) if error.to_string() == crate::cloud::NO_PULL_REQUEST => Ok(()),
            other => other.map(|_| ()),
        }
    }
}

enum Woke {
    Read,
    Idle,
    /// The feed ended (signed out or replaced); subscribe again.
    Lost,
}

#[derive(Default)]
struct Plan {
    deliver: Vec<(String, Vec<InboxEvent>)>,
    skip: Vec<i64>,
    due: Option<Duration>,
}

fn same_pull_request(url: &str, repository: &str, number: u64) -> bool {
    zuse_protocol::pull_request_links::parse_url(url)
        .is_some_and(|(repo, n)| repo.eq_ignore_ascii_case(repository) && n == number)
}

/// Whether an account feed frame may mean new pull request activity.
fn refresh_hint(frame: &Value) -> bool {
    let data = &frame["data"];
    matches!(
        data["type"].as_str(),
        Some("ready" | "reset" | "revalidate")
    ) || data["events"]
        .as_array()
        .is_some_and(|events| events.iter().any(|e| e["kind"] == FEED_KIND))
}

/// One message for `events` in `chat`. `preface` goes before the activity;
/// `force` starts a turn whatever the wake rules say (someone asked for one
/// by name).
fn delivery(chat: &str, events: &[InboxEvent], preface: Option<&str>, force: bool) -> Delivery {
    let text = match preface {
        Some(preface) => format!("{preface}\n\n{}", activity_text(events)),
        None => activity_text(events),
    };
    let first = &events[0];
    let mut parts = vec![chat];
    parts.extend(events.iter().map(|e| e.event_id.as_str()));
    let source = MessageSource::GitHub {
        text: summary(events),
        repository: first.repository.clone(),
        number: first.number,
        url: if first.url.is_empty() {
            format!(
                "https://github.com/{}/pull/{}",
                first.repository, first.number
            )
        } else {
            first.url.clone()
        },
        event: first.kind,
        author: first.author.clone(),
    };
    let waking: Vec<_> = events
        .iter()
        .filter(|e| e.action == EventAction::Wake)
        .collect();
    let wake = if force {
        Wake::Always
    } else if waking.is_empty() {
        Wake::Never
    } else if waking.iter().all(|e| e.kind.is_state_change()) {
        Wake::WhileFollowed {
            recent: Some(STATE_CHANGE_RECENCY),
        }
    } else {
        Wake::WhileFollowed { recent: None }
    };
    Delivery {
        id: format!("github-{}", key(&parts)),
        text,
        instruction: Some(WAKE_INSTRUCTION),
        source: Some(source),
        wake,
        worktree: None,
    }
}

/// The latest turn ran a successful `git push`.
fn pushed(entries: &[SessionMessageEntry]) -> bool {
    let turn = entries
        .iter()
        .rposition(|e| e.role == MessageRole::User)
        .map_or(0, |i| i + 1);
    entries[turn..].iter().flat_map(|e| &e.parts).any(|part| {
        matches!(part, MessagePart::Tool {
            call: zuse_protocol::ToolCall::Exec { command },
            resolved: true,
            is_error: false,
            ..
        } if runs_git_push(command))
    })
}

fn runs_git_push(command: &str) -> bool {
    command.split(['&', ';', '|', '\n']).any(|part| {
        let part = part.trim_start();
        part.starts_with("git push")
            || part.contains(" git push")
            || part.contains("git -C ") && part.contains(" push")
    })
}

/// The GitHub repository (`owner/name`) and current branch of a checkout.
async fn checkout_branch(cwd: &str) -> Result<(String, String)> {
    let git = |args: &'static [&'static str]| async move {
        let output = tokio::process::Command::new("git")
            .arg("-C")
            .arg(cwd)
            .args(args)
            .kill_on_drop(true)
            .output()
            .await?;
        anyhow::ensure!(output.status.success(), "git {} failed", args.join(" "));
        Ok::<_, anyhow::Error>(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };
    let branch = git(&["rev-parse", "--abbrev-ref", "HEAD"]).await?;
    anyhow::ensure!(!branch.is_empty() && branch != "HEAD", "detached checkout");
    Ok((origin_repository(cwd).await?, branch))
}

/// The GitHub repository (`owner/name`) a checkout's `origin` points at.
async fn origin_repository(cwd: &str) -> Result<String> {
    let output = tokio::process::Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(["remote", "get-url", "origin"])
        .kill_on_drop(true)
        .output()
        .await?;
    anyhow::ensure!(output.status.success(), "no origin remote");
    github_repository(String::from_utf8_lossy(&output.stdout).trim())
        .context("origin is not a GitHub repository")
}

/// `owner/name` from an HTTPS or SSH GitHub remote.
fn github_repository(remote: &str) -> Option<String> {
    let path = remote
        .strip_prefix("https://github.com/")
        .or_else(|| remote.strip_prefix("git@github.com:"))
        .or_else(|| remote.strip_prefix("ssh://git@github.com/"))?;
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    zuse_protocol::pull_request_links::valid_repository(path).then(|| path.to_owned())
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(task) = lock(&self.task).take() {
            task.abort();
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The items of a list this app can read; a missing list is an error.
fn known<T: serde::de::DeserializeOwned>(list: &Value) -> Result<Vec<T>> {
    anyhow::ensure!(list.is_array(), "pull request links: list missing");
    Ok(zuse_protocol::skew::known_items_of(list))
}
