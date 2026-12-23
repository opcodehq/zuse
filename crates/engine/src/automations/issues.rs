//! Linear and Jira triggers: watch the connected account's issues, start a run
//! for each new match, and answer on the issue. Neither tracker can reach a
//! computer, so issues are asked for on an interval.
use super::*;
use crate::issue_tracker::{IssueTools, Tracker, TrackerError, look_up};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::OnceLock,
    time::{Duration, Instant},
};
use zuse_protocol::{
    WorkspaceScope,
    issue_tracker::{
        IssueAttachment, IssueTracker, IssueTrigger, TrackedIssue, parse_issue_reference,
    },
};

const INTERVAL_MS: i64 = 60_000;
/// Trackers index changes late; each look reaches back over the last one.
const OVERLAP_MS: i64 = 10 * 60_000;
const MAX_WAIT_MS: i64 = 5 * 60_000;
const MAX_SEEN: usize = 10_000;
/// A connection's tool list and sites are read again after this.
const RECONNECT: Duration = Duration::from_secs(600);
/// How long a chat's later pull requests are still reported on its issue.
const ANSWER_FOR_MS: i64 = 30 * 24 * 60 * 60 * 1000;
/// A refusal (no permission, no such status) is not going to change.
const MAX_REFUSALS: u32 = 3;
const MAX_ISSUE_BYTES: usize = 200_000;
/// What an Intern or a cloud agent gets instead of a file on this computer.
const MAX_INLINE_BYTES: usize = 20_000;

/// What issue triggers need from the rest of the engine.
pub struct IssueServices {
    pub tools: Arc<dyn IssueTools>,
    pub uploads: crate::Uploads,
    pub links: Option<crate::pull_request_links::PullRequestLinks>,
    pub scope: WorkspaceScope,
}

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    /// By automation ID.
    #[serde(default)]
    watches: BTreeMap<String, Watch>,
    /// By run ID.
    #[serde(default)]
    answers: BTreeMap<String, Answer>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Watch {
    triggers: Vec<AutomationTrigger>,
    started_at: i64,
    /// The last complete look; `None` until the issues that already matched
    /// are recorded.
    looked_at: Option<i64>,
    /// Issues that already matched or started a run, and when.
    seen: BTreeMap<String, i64>,
    #[serde(default)]
    failures: u32,
    #[serde(default)]
    next_at: i64,
    #[serde(default)]
    problem: Option<String>,
}
/// What a run still owes its issue.
#[derive(Clone, Serialize, Deserialize)]
struct Answer {
    automation_id: String,
    tracker: IssueTracker,
    key: String,
    site: String,
    chat_id: String,
    rules: IssueTrigger,
    created_at: i64,
    #[serde(default)]
    linked: bool,
    #[serde(default)]
    started: bool,
    #[serde(default)]
    reviewed: bool,
    /// Pull requests already reported.
    #[serde(default)]
    pull_requests: Vec<String>,
    #[serde(default)]
    failures: u32,
    #[serde(default)]
    next_at: i64,
    #[serde(default)]
    problem: Option<String>,
}
impl Answer {
    fn open(&self, now: i64) -> bool {
        now - self.created_at < ANSWER_FOR_MS
            && ((self.rules.comment)
                || (self.rules.start_status.is_some() && !self.started)
                || (self.rules.review_status.is_some() && !self.reviewed))
    }
}

pub(super) struct Intake {
    path: PathBuf,
    saved: Mutex<Saved>,
    services: OnceLock<IssueServices>,
    trackers: tokio::sync::Mutex<HashMap<IssueTracker, (Instant, Arc<Tracker>)>>,
    /// Journal position each chat was last read at for pull requests.
    read_to: Mutex<HashMap<String, Reading>>,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}
impl Drop for Intake {
    fn drop(&mut self) {
        if let Some(task) = lock(&self.task).take() {
            task.abort();
        }
    }
}
fn lock<T>(value: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    value
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
impl Intake {
    pub(super) fn open(root: &Path) -> Self {
        let path = root.join("issue-intake.json");
        let saved = match std::fs::read(&path) {
            // Starting over records what matches now and starts nothing.
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                tracing::warn!(%error, "issue triggers start over");
                Saved::default()
            }),
            Err(_) => Saved::default(),
        };
        Self {
            path,
            saved: Mutex::new(saved),
            services: OnceLock::new(),
            trackers: Default::default(),
            read_to: Default::default(),
            task: Mutex::new(None),
        }
    }
    fn update<T>(&self, change: impl FnOnce(&mut Saved) -> T) -> Result<T> {
        let mut saved = lock(&self.saved);
        let value = change(&mut saved);
        let bytes = serde_json::to_vec(&*saved).map_err(|e| e.to_string())?;
        let parent = self.path.parent().ok_or("No store directory")?;
        let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
        std::io::Write::write_all(&mut file, &bytes)
            .and_then(|()| file.as_file().sync_all())
            .map_err(|e| e.to_string())?;
        file.persist(&self.path).map_err(|e| e.to_string())?;
        Ok(value)
    }
    /// What stops an automation's issues from arriving or being answered.
    pub(super) fn problem(&self, automation: &str) -> Option<String> {
        let saved = lock(&self.saved);
        let watching = saved
            .watches
            .get(automation)
            .and_then(|w| w.problem.clone());
        watching.or_else(|| {
            saved
                .answers
                .values()
                .filter(|a| a.automation_id == automation)
                .max_by_key(|a| a.created_at)
                .and_then(|a| a.problem.clone())
        })
    }
    /// Everything watched or owed is due now.
    #[cfg(test)]
    pub(super) fn make_due(&self) {
        let mut saved = lock(&self.saved);
        saved.watches.values_mut().for_each(|w| w.next_at = 0);
        saved.answers.values_mut().for_each(|a| a.next_at = 0);
    }
    pub(super) async fn stop(&self) {
        let task = lock(&self.task).take();
        if let Some(task) = task {
            let _ = task.await;
        }
    }
}
fn wait(failures: u32) -> i64 {
    (INTERVAL_MS << failures.min(4)).min(MAX_WAIT_MS)
}
/// How far a run's chat was read. Its transcript is written a moment after its
/// journal, so a chat that stopped is read once more later before it is left alone.
#[derive(Clone, Copy)]
struct Reading {
    cursor: u64,
    first_at: i64,
    last_at: i64,
    /// No other run shares the chat, so pull requests it owns are this run's.
    alone: bool,
}
const TRANSCRIPT_LAG_MS: i64 = 10_000;

/// One issue across sites and trackers.
fn identity(issue: &TrackedIssue) -> String {
    format!("{}:{}:{}", issue.tracker.source(), issue.site, issue.key)
}
/// The chat title of a run an issue started.
pub(super) fn chat_title(event: &AutomationDispatch) -> Option<String> {
    IssueTracker::from_source(&event.source)?;
    let title = format!(
        "{} {}",
        event.context.get("key")?,
        event.context.get("title")?
    );
    Some(zuse_automations::bounded_text(&title, 200))
}
fn triggers(config: &AutomationConfig) -> Vec<AutomationTrigger> {
    config
        .triggers
        .iter()
        .filter(|t| t.issue().is_some())
        .cloned()
        .collect()
}

impl Automations {
    /// Give issue triggers the connected plugins. Without this they never run.
    pub fn set_issue_services(&self, services: IssueServices) {
        let _ = self.inner.issues.services.set(services);
    }
    fn issue_services(&self) -> Result<&IssueServices> {
        self.inner
            .issues
            .services
            .get()
            .ok_or_else(|| "Issue triggers are unavailable on this engine".into())
    }
    #[cfg(test)]
    pub(super) fn issue_tools_for_test(&self) -> Arc<dyn IssueTools> {
        self.issue_services().expect("services").tools.clone()
    }
    /// The issue a pasted link or key names.
    pub async fn issue(&self, text: &str) -> Result<IssueAttachment> {
        let reference = parse_issue_reference(text).ok_or("Not an issue link or key")?;
        let issue = look_up(&reference, self.issue_services()?.tools.clone())
            .await
            .map_err(|e| e.to_string())?;
        Ok(IssueAttachment {
            key: issue.key.clone(),
            title: issue.title.clone(),
            file_name: issue.file_name(),
            text: issue.markdown(MAX_ISSUE_BYTES),
        })
    }
    /// The file an issue run attaches, only from this engine's own uploads.
    pub(super) fn issue_attachment(&self, event: &AutomationDispatch) -> Option<String> {
        IssueTracker::from_source(&event.source)?;
        let path = PathBuf::from(event.context.get("attachment")?);
        let uploads = &self.inner.issues.services.get()?.uploads;
        (path.parent() == Some(uploads.dir()) && path.is_file())
            .then(|| path.to_string_lossy().into_owned())
    }

    pub(super) fn start_issues(&self) {
        let mut task = lock(&self.inner.issues.task);
        if task.is_some() || self.inner.issues.services.get().is_none() {
            return;
        }
        let weak = Arc::downgrade(&self.inner);
        let stop = self.inner.stop.clone();
        let mut changes = self.watch();
        *task = Some(tokio::spawn(async move {
            loop {
                let Some(inner) = weak.upgrade() else { break };
                let service = Automations { inner };
                changes.borrow_and_update();
                let delay = tokio::select! {
                    _ = stop.cancelled() => break,
                    delay = service.issue_tick() => delay,
                };
                drop(service);
                tokio::select! {
                    _ = stop.cancelled() => break,
                    changed = changes.changed() => if changed.is_err() { break },
                    _ = tokio::time::sleep(delay) => {}
                }
            }
        }));
    }
    /// Look for issues that are due, answer what is owed, and say how long
    /// nothing else is.
    pub(super) async fn issue_tick(&self) -> Duration {
        if let Err(error) = self.watch_issues().await {
            tracing::warn!(%error, "issue triggers will retry");
        }
        if let Err(error) = self.answer_issues().await {
            tracing::warn!(%error, "issue comments will retry");
        }
        let now = crate::now_ms();
        let saved = lock(&self.inner.issues.saved);
        let next = saved
            .watches
            .values()
            .map(|w| w.next_at)
            .chain(
                saved
                    .answers
                    .values()
                    .filter(|a| a.open(now))
                    .map(|a| a.next_at),
            )
            .min();
        match next {
            Some(at) => Duration::from_millis((at - now).clamp(1_000, MAX_WAIT_MS) as u64),
            None => Duration::from_secs(86_400),
        }
    }
    async fn tracker(&self, kind: IssueTracker) -> std::result::Result<Arc<Tracker>, TrackerError> {
        let services = self
            .issue_services()
            .map_err(|_| TrackerError::NotConnected(kind))?;
        let mut trackers = self.inner.issues.trackers.lock().await;
        if let Some((at, tracker)) = trackers.get(&kind)
            && at.elapsed() < RECONNECT
        {
            return Ok(tracker.clone());
        }
        let tracker = Arc::new(Tracker::connect(kind, services.tools.clone()).await?);
        trackers.insert(kind, (Instant::now(), tracker.clone()));
        Ok(tracker)
    }
    /// After any failure the connection is read again.
    async fn forget_tracker(&self, kind: IssueTracker) {
        self.inner.issues.trackers.lock().await.remove(&kind);
    }

    async fn watch_issues(&self) -> Result<()> {
        let now = crate::now_ms();
        let wanted: Vec<Automation> = self
            .inner
            .store
            .read()
            .definitions
            .into_values()
            .filter(|a| a.config.enabled && !triggers(&a.config).is_empty())
            .collect();
        let changed = {
            let saved = lock(&self.inner.issues.saved);
            saved.watches.len() != wanted.len()
                || wanted.iter().any(|a| {
                    saved
                        .watches
                        .get(&a.id)
                        .is_none_or(|w| w.triggers != triggers(&a.config))
                })
        };
        if changed {
            // Turned off, deleted or edited: a new watch starts from the
            // issues that match then, so old ones don't all start chats.
            self.inner.issues.update(|saved| {
                saved.watches.retain(|id, watch| {
                    wanted
                        .iter()
                        .any(|a| a.id == *id && triggers(&a.config) == watch.triggers)
                });
                for a in &wanted {
                    saved.watches.entry(a.id.clone()).or_insert_with(|| Watch {
                        triggers: triggers(&a.config),
                        started_at: now,
                        looked_at: None,
                        seen: BTreeMap::new(),
                        failures: 0,
                        next_at: 0,
                        problem: None,
                    });
                }
            })?;
        }
        for automation in wanted {
            let Some(watch) = lock(&self.inner.issues.saved)
                .watches
                .get(&automation.id)
                .filter(|w| w.next_at <= crate::now_ms())
                .cloned()
            else {
                continue;
            };
            let looked = crate::now_ms();
            let result = self.look_for_issues(&automation, &watch).await;
            if let Err(error) = &result {
                tracing::info!(automation = %automation.id, %error, "issue trigger will retry");
                for trigger in &watch.triggers {
                    if let Some((kind, _)) = trigger.issue() {
                        self.forget_tracker(kind).await;
                    }
                }
            }
            self.inner.issues.update(|saved| {
                let Some(watch) = saved.watches.get_mut(&automation.id) else {
                    return;
                };
                match result {
                    Ok(()) => {
                        watch.looked_at = Some(looked);
                        watch.failures = 0;
                        watch.problem = None;
                    }
                    Err(error) => {
                        // Someone may be connecting the account right now.
                        let mut trackers =
                            watch.triggers.iter().filter_map(AutomationTrigger::issue);
                        let account = trackers.any(|(kind, _)| {
                            error == TrackerError::NotConnected(kind).to_string()
                                || error == TrackerError::NeedsAuth(kind).to_string()
                        });
                        watch.failures = match account {
                            true => 0,
                            false => watch.failures.saturating_add(1),
                        };
                        watch.problem = Some(error);
                    }
                }
                watch.next_at = crate::now_ms() + wait(watch.failures);
            })?;
        }
        Ok(())
    }
    async fn look_for_issues(&self, automation: &Automation, watch: &Watch) -> Result<()> {
        let since = watch.looked_at.map(|at| at - OVERLAP_MS);
        let mut matched: Vec<(String, IssueTrigger, TrackedIssue)> = vec![];
        for trigger in &watch.triggers {
            let Some((kind, rules)) = trigger.issue() else {
                continue;
            };
            let tracker = self.tracker(kind).await.map_err(|e| e.to_string())?;
            for event in &rules.events {
                let found = tracker
                    .find(rules, event, since)
                    .await
                    .map_err(|e| e.to_string())?;
                if !found.complete {
                    return Err(format!(
                        "Too many {} issues match. Narrow the trigger to fewer projects.",
                        kind.name()
                    ));
                }
                for issue in found.issues {
                    let id = identity(&issue);
                    if !watch.seen.contains_key(&id)
                        && !matched.iter().any(|(_, _, m)| identity(m) == id)
                    {
                        matched.push((event.clone(), rules.clone(), issue));
                    }
                }
            }
        }
        if watch.looked_at.is_none() {
            let now = crate::now_ms();
            return self.see(
                &automation.id,
                matched.iter().map(|(_, _, i)| (identity(i), now)),
            );
        }
        for (event, rules, issue) in matched {
            let tracker = self
                .tracker(issue.tracker)
                .await
                .map_err(|e| e.to_string())?;
            let site = Some(issue.site.as_str()).filter(|site| !site.is_empty());
            let issue = tracker
                .issue(&issue.key, site)
                .await
                .map_err(|e| e.to_string())?;
            let labels: Vec<&str> = issue.labels.iter().map(String::as_str).collect();
            if !rules.matches(&event, issue.project(), &labels, &issue.status) {
                continue; // It changed again before it was read.
            }
            let dispatch = self.issue_event(automation, watch, &event, &issue)?;
            match self.dispatch(dispatch).await {
                Ok(_) => {}
                // Dispatched before a restart; the issue has changed since.
                Err(error) if error.contains("already used") => {}
                Err(error) => return Err(error),
            }
            self.see(&automation.id, [(identity(&issue), crate::now_ms())])?;
        }
        Ok(())
    }
    fn see(&self, id: &str, issues: impl IntoIterator<Item = (String, i64)>) -> Result<()> {
        self.inner.issues.update(|saved| {
            if let Some(watch) = saved.watches.get_mut(id) {
                watch.seen.extend(issues);
                while watch.seen.len() > MAX_SEEN {
                    let oldest = watch.seen.iter().min_by_key(|(_, at)| **at);
                    let Some(oldest) = oldest.map(|(id, _)| id.clone()) else {
                        break;
                    };
                    watch.seen.remove(&oldest);
                }
            }
        })
    }
    fn issue_event(
        &self,
        automation: &Automation,
        watch: &Watch,
        event: &str,
        issue: &TrackedIssue,
    ) -> Result<AutomationDispatch> {
        let short = |text: &str| zuse_automations::bounded_text(text, 2_000);
        let mut context: BTreeMap<String, String> = [
            ("event", event.to_owned()),
            ("key", issue.key.clone()),
            ("title", short(&issue.title)),
            ("url", short(&issue.url)),
            ("project", issue.project().to_owned()),
            ("status", short(&issue.status)),
            ("labels", short(&issue.labels.join("\n"))),
            ("site", issue.site.clone()),
        ]
        .map(|(key, value)| (key.to_owned(), value))
        .into();
        let elsewhere = automation.config.action == AutomationAction::Intern
            || automation.config.cloud_machine.is_some();
        let prompt = if elsewhere {
            issue.markdown(MAX_INLINE_BYTES)
        } else {
            use base64::Engine as _;
            let uploads = &self.issue_services()?.uploads;
            let id = crate::new_id();
            let text = issue.markdown(MAX_ISSUE_BYTES);
            let bytes = base64::engine::general_purpose::STANDARD.encode(text);
            let path = uploads
                .append(&id, &bytes, Some(0))
                .and_then(|()| uploads.commit(&id, &issue.file_name()))
                .map_err(|e| e.to_string())?;
            context.insert("attachment".into(), path);
            String::new()
        };
        Ok(AutomationDispatch {
            automation_id: automation.id.clone(),
            // The same issue may start a run again only under a new watch.
            event_id: format!("{}:{}", watch.started_at, identity(issue)),
            source: issue.tracker.source().into(),
            prompt,
            context,
        })
    }

    async fn answer_issues(&self) -> Result<()> {
        let now = crate::now_ms();
        let runs = self.inner.store.read().runs;
        let owed: Vec<(String, Answer)> = {
            let saved = lock(&self.inner.issues.saved);
            runs.iter()
                .filter(|r| r.view.started_at.is_some())
                .filter(|r| !saved.answers.contains_key(&r.view.id))
                .filter_map(|r| Some((r.view.id.clone(), answer_for(r)?)))
                .collect()
        };
        let old = lock(&self.inner.issues.saved)
            .answers
            .iter()
            .any(|(id, a)| {
                now - a.created_at >= ANSWER_FOR_MS && !runs.iter().any(|r| r.view.id == *id)
            });
        if !owed.is_empty() || old {
            self.inner.issues.update(|saved| {
                saved.answers.extend(owed);
                saved.answers.retain(|id, a| {
                    now - a.created_at < ANSWER_FOR_MS || runs.iter().any(|r| r.view.id == *id)
                });
            })?;
        }
        let due: Vec<(String, Answer)> = lock(&self.inner.issues.saved)
            .answers
            .iter()
            .filter(|(_, a)| a.open(now) && a.next_at <= now)
            .map(|(id, a)| (id.clone(), a.clone()))
            .collect();
        for (run, mut answer) in due {
            match self.answer(&run, &mut answer).await {
                Ok(()) => {
                    answer.failures = 0;
                    answer.problem = None;
                }
                Err(error) => {
                    self.forget_tracker(answer.tracker).await;
                    answer.failures += 1;
                    answer.problem = Some(format!("Couldn't update {}. {error}", answer.key));
                    tracing::info!(%run, %error, "issue answer will retry");
                    if matches!(
                        error,
                        TrackerError::Refused(..) | TrackerError::Unsupported(..)
                    ) && answer.failures >= MAX_REFUSALS
                    {
                        // Leave the reason up and stop asking.
                        answer.rules.comment = false;
                        answer.rules.start_status = None;
                        answer.rules.review_status = None;
                    }
                }
            }
            answer.next_at = crate::now_ms() + wait(answer.failures);
            self.inner.issues.update(|saved| {
                saved.answers.insert(run, answer);
            })?;
        }
        Ok(())
    }
    async fn answer(
        &self,
        run: &str,
        answer: &mut Answer,
    ) -> std::result::Result<(), TrackerError> {
        // Each step is saved as soon as it is done, so a restart or a later
        // failure doesn't repeat it.
        let save = |answer: &Answer| {
            let _ = self.inner.issues.update(|saved| {
                saved.answers.insert(run.to_owned(), answer.clone());
            });
        };
        if answer.rules.comment && !answer.linked {
            let text = match self.chat_link(&answer.chat_id) {
                Some(link) => format!("Zuse started a chat for this issue: {link}"),
                None => "Zuse started a chat for this issue.".into(),
            };
            self.comment_once(answer, &text).await?;
            answer.linked = true;
            save(answer);
        }
        if let Some(status) = answer.rules.start_status.clone()
            && !answer.started
        {
            self.tracker(answer.tracker)
                .await?
                .set_status(&answer.key, &answer.site, &status)
                .await?;
            answer.started = true;
            save(answer);
        }
        let opened = self.pull_requests_of(run, &answer.chat_id);
        for url in opened.iter().flat_map(|(_, urls)| urls) {
            if answer.pull_requests.contains(url) {
                continue;
            }
            if answer.rules.comment {
                let text = format!("Zuse opened a pull request for this issue: {url}");
                self.comment_once(answer, &text).await?;
            }
            answer.pull_requests.push(url.clone());
            save(answer);
        }
        if let Some(status) = answer.rules.review_status.clone()
            && !answer.reviewed
            && !answer.pull_requests.is_empty()
        {
            self.tracker(answer.tracker)
                .await?
                .set_status(&answer.key, &answer.site, &status)
                .await?;
            answer.reviewed = true;
            save(answer);
        }
        if let Some((reading, _)) = opened {
            lock(&self.inner.issues.read_to).insert(run.to_owned(), reading);
        }
        Ok(())
    }
    /// A comment whose reply was lost must not be posted again.
    async fn comment_once(
        &self,
        answer: &Answer,
        text: &str,
    ) -> std::result::Result<(), TrackerError> {
        let tracker = self.tracker(answer.tracker).await?;
        let site = Some(answer.site.as_str()).filter(|site| !site.is_empty());
        if answer.failures > 0 {
            let issue = tracker.issue(&answer.key, site).await?;
            if issue.comments.iter().any(|c| c.body.contains(text)) {
                return Ok(());
            }
        }
        tracker.comment(&answer.key, &answer.site, text).await
    }
    fn chat_link(&self, chat: &str) -> Option<String> {
        // A chat inside a cloud computer has no link of its own here.
        if self.inner.remote_schedules.load(Ordering::Acquire) || chat.is_empty() {
            return None;
        }
        let auth = lock(&self.inner.cloud_identity)
            .as_ref()
            .map(|identity| identity.state().to_proto());
        let locator = crate::chat_links::workspace_locator(
            Some(self.inner.issues.services.get()?.scope),
            auth.as_ref(),
            Some(self.inner.docs.device_id()),
        )?;
        Some(crate::chat_links::zuse_conversation_link(chat, &locator))
    }
    /// Pull requests the run's chat opened. A chat that several issues
    /// continue counts each one for the issue it was working on. An unmoved
    /// transcript is not read again; pull requests opened with the app's own
    /// button never show up there and are always looked up.
    fn pull_requests_of(&self, run: &str, chat: &str) -> Option<(Reading, Vec<String>)> {
        if chat.is_empty() {
            return None;
        }
        let cursor = self.inner.sessions.journal_cursor(chat).ok()?;
        let now = crate::now_ms();
        let before = lock(&self.inner.issues.read_to)
            .get(run)
            .copied()
            .filter(|r| r.cursor == cursor);
        let settled = before.filter(|r| r.last_at - r.first_at >= TRANSCRIPT_LAG_MS);
        let (mut urls, alone) = match settled {
            Some(reading) => (vec![], reading.alone),
            None => {
                let entries = self.inner.docs.chat_entries(chat).ok()?;
                let mine = format!("automation-message:{run}");
                let start = entries.iter().position(|e| e.id == mine)?;
                let of_a_run =
                    |e: &zuse_model::SessionMessageEntry| e.id.starts_with("automation-message:");
                let rest = &entries[start + 1..];
                let end = rest.iter().position(of_a_run);
                (
                    crate::pr_watch::pull_requests_in(&rest[..end.unwrap_or(rest.len())]),
                    end.is_none() && !entries[..start].iter().any(of_a_run),
                )
            }
        };
        let links = self.inner.issues.services.get();
        for owned in links
            .and_then(|s| s.links.as_ref())
            .filter(|_| alone)
            .map(|links| links.owned(Some(chat)))
            .unwrap_or_default()
        {
            if !urls.contains(&owned.url) {
                urls.push(owned.url);
            }
        }
        let reading = Reading {
            cursor,
            first_at: before.map_or(now, |r| r.first_at),
            last_at: now,
            alone,
        };
        Some((reading, urls))
    }
}
fn answer_for(run: &StoredRun) -> Option<Answer> {
    let tracker = IssueTracker::from_source(&run.event.source)?;
    let of = |key: &str| run.event.context.get(key).cloned().unwrap_or_default();
    let (labels, status, project) = (of("labels"), of("status"), of("project"));
    let labels: Vec<&str> = labels.split('\n').collect();
    let rules = run
        .config
        .triggers
        .iter()
        .filter_map(AutomationTrigger::issue)
        .find(|(kind, rules)| {
            *kind == tracker && rules.matches(&of("event"), &project, &labels, &status)
        })?
        .1
        .clone();
    Some(Answer {
        automation_id: run.view.automation_id.clone(),
        tracker,
        key: of("key"),
        site: of("site"),
        chat_id: run.view.chat_id.clone(),
        rules,
        created_at: run.view.created_at,
        linked: false,
        started: false,
        reviewed: false,
        pull_requests: vec![],
        failures: 0,
        next_at: 0,
        problem: None,
    })
}
