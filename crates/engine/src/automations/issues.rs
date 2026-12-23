//! Linear and Jira triggers: watch the connected account's issues, start a run
//! for each new match, and answer on the issue. Neither tracker can reach a
//! computer, so issues are asked for on an interval.
use super::*;
use crate::issue_tracker::{IssueTools, Tracker, TrackerError, look_up};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{OnceLock, atomic::AtomicI64},
    time::{Duration, Instant},
};
use zuse_protocol::{
    interns::InternStatus,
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
/// A chat with nothing new for its issue is read this rarely while it is idle.
const IDLE_MS: i64 = 15 * 60_000;
/// Moving `looked_at` forward is only worth a write this often: an older one
/// makes the first look after a restart reach back further.
const REMEMBER_MS: i64 = 60 * 60_000;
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
    /// Issues that matched and still have to start a run: there was no room,
    /// or their run was skipped before it began.
    #[serde(default)]
    waiting: BTreeMap<String, Waiting>,
    #[serde(default)]
    failures: u32,
    #[serde(default)]
    next_at: i64,
    #[serde(default)]
    problem: Option<Problem>,
}
#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Waiting {
    tracker: IssueTracker,
    key: String,
    site: String,
    event: String,
}
/// Why issues don't arrive or aren't answered, in words.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Problem {
    pub(super) text: String,
    /// The tracker to connect, or sign in to again, to clear it.
    #[serde(default)]
    pub(super) account: Option<IssueTracker>,
}
impl From<TrackerError> for Problem {
    fn from(error: TrackerError) -> Self {
        Self {
            account: error.account(),
            text: error.to_string(),
        }
    }
}
impl From<String> for Problem {
    fn from(text: String) -> Self {
        Self {
            text,
            account: None,
        }
    }
}
/// What a run still owes its issue.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Answer {
    automation_id: String,
    tracker: IssueTracker,
    key: String,
    site: String,
    chat_id: String,
    /// The trigger that started the run, as it was then.
    rules: IssueTrigger,
    created_at: i64,
    /// The first comment is posted, or wasn't wanted at the time. Likewise
    /// for the two status moves.
    #[serde(default)]
    announced: bool,
    #[serde(default)]
    started: bool,
    #[serde(default)]
    reviewed: bool,
    /// Pull requests already dealt with.
    #[serde(default)]
    pull_requests: Vec<String>,
    /// What the tracker refused, by step, and how often.
    #[serde(default)]
    refused: BTreeMap<String, Refused>,
    #[serde(default)]
    failures: u32,
    #[serde(default)]
    next_at: i64,
    #[serde(default)]
    problem: Option<Problem>,
}
#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Refused {
    times: u32,
    text: String,
}
const COMMENT: &str = "comment";
fn move_to(status: &str) -> String {
    format!("status:{status}")
}
impl Answer {
    /// Whether anything is left to do under the automation's `rules` now.
    fn open(&self, rules: &IssueTrigger, now: i64) -> bool {
        now - self.created_at < ANSWER_FOR_MS
            && (!self.announced
                || !self.started
                || rules.comment
                || (rules.review_status.is_some() && !self.reviewed))
    }
    /// The automation's rules for this issue as they are now. `None` stops
    /// the answer: the automation is off or gone, or its trigger is.
    fn rules_now(&self, automation: Option<&Automation>) -> Option<IssueTrigger> {
        let config = &automation.filter(|a| a.config.enabled)?.config;
        let mut same = config
            .triggers
            .iter()
            .filter_map(AutomationTrigger::issue)
            .filter(|(kind, _)| *kind == self.tracker)
            .map(|(_, rules)| rules)
            .collect::<Vec<_>>();
        same.sort_by_key(|rules| watched(rules) != watched(&self.rules));
        same.first().map(|rules| (*rules).clone())
    }
    /// Count one step's outcome. True when it is over: done, or refused so
    /// often that asking again is pointless.
    fn settle(
        &mut self,
        step: String,
        result: std::result::Result<(), TrackerError>,
    ) -> std::result::Result<bool, TrackerError> {
        match result {
            Ok(()) => {
                self.refused.remove(&step);
                Ok(true)
            }
            Err(error @ (TrackerError::Refused(..) | TrackerError::Unsupported(..))) => {
                let refused = self.refused.entry(step).or_insert(Refused {
                    times: 0,
                    text: String::new(),
                });
                refused.times += 1;
                refused.text = error.to_string();
                Ok(refused.times >= MAX_REFUSALS)
            }
            Err(error) => Err(error),
        }
    }
    fn trouble(&self, rules: &IssueTrigger) -> Option<Problem> {
        let wanted = |step: &str| {
            (rules.comment && step == COMMENT)
                || [&rules.start_status, &rules.review_status]
                    .into_iter()
                    .flatten()
                    .any(|status| step == move_to(status))
        };
        let refused = || {
            let mut refused = self.refused.iter().filter(|(step, _)| wanted(step));
            refused.next().map(|(_, r)| Problem::from(r.text.clone()))
        };
        self.problem
            .clone()
            .or_else(refused)
            .map(|problem| Problem {
                text: format!("Couldn't update {}. {}", self.key, problem.text),
                ..problem
            })
    }
}
/// The part of a trigger that decides which issues match. What is written
/// back can change without starting the watch over.
fn watched(rules: &IssueTrigger) -> IssueTrigger {
    IssueTrigger {
        comment: true,
        start_status: None,
        review_status: None,
        ..rules.clone()
    }
}

pub(super) struct Intake {
    path: PathBuf,
    saved: Mutex<Saved>,
    /// When `saved` was last written.
    written_at: AtomicI64,
    services: OnceLock<IssueServices>,
    trackers: tokio::sync::Mutex<HashMap<IssueTracker, (Instant, Arc<Tracker>)>>,
    /// Journal position each chat was last read at for pull requests.
    read_to: Mutex<HashMap<String, u64>>,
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
            written_at: AtomicI64::new(0),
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
        self.written_at.store(crate::now_ms(), Ordering::Release);
        Ok(value)
    }
    /// What stops an automation's issues from arriving or being answered.
    pub(super) fn problem(&self, automation: &Automation) -> Option<Problem> {
        let saved = lock(&self.saved);
        let watching = saved.watches.get(&automation.id);
        watching.and_then(|w| w.problem.clone()).or_else(|| {
            let mut answers: Vec<&Answer> = saved
                .answers
                .values()
                .filter(|a| a.automation_id == automation.id)
                .collect();
            answers.sort_by_key(|a| a.created_at);
            let newest = answers.last()?;
            newest.trouble(&newest.rules_now(Some(automation))?)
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
/// One issue across sites and trackers.
fn identity(issue: &TrackedIssue) -> String {
    format!("{}:{}:{}", issue.tracker.source(), issue.site, issue.key)
}
/// The issue key of an event an issue caused.
pub(super) fn key(event: &AutomationDispatch) -> Option<String> {
    IssueTracker::from_source(&event.source)?;
    event.context.get("key").cloned()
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
        .filter_map(|trigger| match trigger {
            AutomationTrigger::Linear(rules) => Some(AutomationTrigger::Linear(watched(rules))),
            AutomationTrigger::Jira(rules) => Some(AutomationTrigger::Jira(watched(rules))),
            _ => None,
        })
        .collect()
}
/// What an issue's event ID starts with under one watch.
fn event_base(watch: &Watch, identity: &str) -> String {
    format!("{}:{identity}", watch.started_at)
}
/// The runs an issue was given under one watch, oldest first.
fn runs_for<'a>(
    runs: &'a [StoredRun],
    automation: &str,
    watch: &Watch,
    identity: &str,
) -> Vec<&'a StoredRun> {
    let base = event_base(watch, identity);
    runs.iter()
        .filter(|r| r.view.automation_id == automation)
        .filter(|r| {
            r.event
                .event_id
                .strip_prefix(&base)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('#'))
        })
        .collect()
}
/// Issues whose newest run never began because the automation was edited (or,
/// with `queued`, is about to be skipped for that).
fn unstarted(
    runs: &[StoredRun],
    automation: &str,
    watch: &Watch,
    queued: bool,
) -> BTreeMap<String, Waiting> {
    let mut found = BTreeMap::new();
    let mine = runs.iter().filter(|r| r.view.automation_id == automation);
    for run in mine {
        let of = |name: &str| run.event.context.get(name).cloned().unwrap_or_default();
        let Some(tracker) = IssueTracker::from_source(&run.event.source) else {
            continue;
        };
        let identity = format!("{}:{}:{}", tracker.source(), of("site"), of("key"));
        if !run
            .event
            .event_id
            .starts_with(&event_base(watch, &identity))
        {
            continue;
        }
        let skipped = run.view.status == AutomationRunStatus::Skipped
            && run.view.error.as_deref() == Some(CHANGED);
        let doomed = queued
            && run.view.status == AutomationRunStatus::Queued
            && run.command.is_none()
            && !run.cloud_launch_pending;
        if skipped || doomed {
            let waiting = Waiting {
                tracker,
                key: of("key"),
                site: of("site"),
                event: of("event"),
            };
            found.insert(identity, waiting);
        } else {
            found.remove(&identity);
        }
    }
    found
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
        let definitions = self.inner.store.read().definitions;
        let saved = lock(&self.inner.issues.saved);
        let next = saved
            .watches
            .values()
            .map(|w| w.next_at)
            .chain(
                saved
                    .answers
                    .values()
                    .filter(|a| {
                        a.rules_now(definitions.get(&a.automation_id))
                            .is_some_and(|rules| a.open(&rules, now))
                    })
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
            // issues that match then, so old ones don't all start chats. One
            // that was about to start keeps its place across an edit.
            let runs = self.inner.store.read().runs;
            self.inner.issues.update(|saved| {
                let mut kept: BTreeMap<String, BTreeMap<String, Waiting>> = saved
                    .watches
                    .iter()
                    .map(|(id, watch)| {
                        let mut waiting = unstarted(&runs, id, watch, true);
                        waiting.extend(watch.waiting.clone());
                        (id.clone(), waiting)
                    })
                    .collect();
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
                        waiting: kept.remove(&a.id).unwrap_or_default(),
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
                tracing::info!(automation = %automation.id, error = %error.text, "issue trigger will retry");
                for trigger in &watch.triggers {
                    if let Some((kind, _)) = trigger.issue() {
                        self.forget_tracker(kind).await;
                    }
                }
            }
            let now = crate::now_ms();
            let mut worth_writing = watch.looked_at.is_none()
                || now - self.inner.issues.written_at.load(Ordering::Acquire) >= REMEMBER_MS;
            let change = |saved: &mut Saved| {
                let Some(watch) = saved.watches.get_mut(&automation.id) else {
                    return;
                };
                let before = watch.problem.take();
                match result {
                    Ok(()) => {
                        watch.looked_at = Some(looked);
                        watch.failures = 0;
                    }
                    Err(problem) => {
                        // Someone may be connecting the account right now.
                        watch.failures = match problem.account {
                            Some(_) => 0,
                            None => watch.failures.saturating_add(1),
                        };
                        watch.problem = Some(problem);
                    }
                }
                watch.next_at = now + wait(watch.failures);
                worth_writing |= before != watch.problem;
            };
            change(&mut lock(&self.inner.issues.saved));
            if worth_writing {
                self.inner.issues.update(|_| ())?;
            }
        }
        Ok(())
    }
    /// Why an issue has to wait before it starts a run.
    fn held_back(&self, automation: &Automation) -> bool {
        let state = self.inner.store.read();
        let paused = || {
            automation.config.action == AutomationAction::Intern
                && automation.config.intern_id.as_deref().is_some_and(|id| {
                    self.intern(id)
                        .is_ok_and(|intern| intern.status != InternStatus::Active)
                })
        };
        no_room(&state, automation, crate::now_ms()).is_some() || paused()
    }
    async fn look_for_issues(
        &self,
        automation: &Automation,
        watch: &Watch,
    ) -> std::result::Result<(), Problem> {
        let since = watch.looked_at.map(|at| at - OVERLAP_MS);
        let mut waiting = watch.waiting.clone();
        let runs = self.inner.store.read().runs;
        for (id, issue) in unstarted(&runs, &automation.id, watch, false) {
            // Seen until its run was skipped; taken back once.
            if watch.seen.contains_key(&id) {
                waiting.entry(id).or_insert(issue);
            }
        }
        for trigger in &watch.triggers {
            let Some((kind, rules)) = trigger.issue() else {
                continue;
            };
            let tracker = self.tracker(kind).await?;
            for event in &rules.events {
                let found = tracker.find(rules, event, since).await?;
                if !found.complete {
                    return Err(Problem::from(format!(
                        "Too many {} issues match. Narrow the trigger.",
                        kind.name()
                    )));
                }
                let new: Vec<TrackedIssue> = found
                    .issues
                    .into_iter()
                    .filter(|issue| {
                        let id = identity(issue);
                        !watch.seen.contains_key(&id) && !waiting.contains_key(&id)
                    })
                    .collect();
                if watch.looked_at.is_none() {
                    let now = crate::now_ms();
                    self.see(&automation.id, new.iter().map(|i| (identity(i), now)))?;
                    continue;
                }
                waiting.extend(new.into_iter().map(|issue| {
                    let place = Waiting {
                        tracker: kind,
                        event: event.clone(),
                        key: issue.key.clone(),
                        site: issue.site.clone(),
                    };
                    (identity(&issue), place)
                }));
            }
        }
        if waiting != watch.waiting {
            // From here on none is lost, whatever becomes of its run.
            self.inner.issues.update(|saved| {
                if let Some(watch) = saved.watches.get_mut(&automation.id) {
                    watch.seen.retain(|id, _| !waiting.contains_key(id));
                    watch.waiting = waiting.clone();
                }
            })?;
        }
        for (id, place) in waiting {
            if self.held_back(automation) {
                break;
            }
            let tracker = self.tracker(place.tracker).await?;
            let site = Some(place.site.as_str()).filter(|site| !site.is_empty());
            let issue = match tracker.issue(&place.key, site).await {
                Ok(issue) => issue,
                // Deleted or moved while it waited: the others still start.
                Err(TrackerError::Refused(_, error)) => {
                    tracing::info!(key = %place.key, %error, "a waiting issue can't be read");
                    self.pass_over(&automation.id, &id)?;
                    continue;
                }
                Err(error) => return Err(error.into()),
            };
            let labels: Vec<&str> = issue.labels.iter().map(String::as_str).collect();
            let wanted = watch
                .triggers
                .iter()
                .filter_map(AutomationTrigger::issue)
                .any(|(kind, rules)| {
                    kind == place.tracker
                        && rules.matches(&place.event, issue.project(), &labels, &issue.status)
                });
            if !wanted {
                // It changed again before it was read; a later match is new.
                self.pass_over(&automation.id, &id)?;
                continue;
            }
            // The number of runs it already had keeps the ID the same after a
            // restart and different after a run that never began.
            let begun = |r: &&StoredRun| r.view.status != AutomationRunStatus::Skipped;
            let state = self.inner.store.read();
            let past = runs_for(&state.runs, &automation.id, watch, &id);
            if past.last().filter(|r| begun(r)).is_none() {
                let event_id = match past.len() {
                    0 => event_base(watch, &id),
                    n => format!("{}#{n}", event_base(watch, &id)),
                };
                let dispatch = self.issue_event(automation, event_id, &place.event, &issue)?;
                if self.dispatch(dispatch).await?.status == AutomationRunStatus::Skipped {
                    continue; // The room went to another run; its place is kept.
                }
            }
            self.see(&automation.id, [(id, crate::now_ms())])?;
        }
        Ok(())
    }
    /// It doesn't match now, and starts a run if it does again.
    fn pass_over(&self, automation: &str, issue: &str) -> Result<()> {
        self.inner.issues.update(|saved| {
            if let Some(watch) = saved.watches.get_mut(automation) {
                watch.waiting.remove(issue);
            }
        })
    }
    /// These issues need no run any more.
    fn see(&self, id: &str, issues: impl IntoIterator<Item = (String, i64)>) -> Result<()> {
        self.inner.issues.update(|saved| {
            if let Some(watch) = saved.watches.get_mut(id) {
                for (issue, at) in issues {
                    watch.waiting.remove(&issue);
                    watch.seen.insert(issue, at);
                }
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
        event_id: String,
        event: &str,
        issue: &TrackedIssue,
    ) -> Result<AutomationDispatch> {
        let short = |text: &str| zuse_automations::bounded_text(text, 2_000);
        let mut context: BTreeMap<String, String> = [
            ("event", event.to_owned()),
            ("key", issue.key.clone()),
            (
                "title",
                short(&issue.title.split_whitespace().collect::<Vec<_>>().join(" ")),
            ),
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
            event_id,
            source: issue.tracker.source().into(),
            prompt,
            context,
        })
    }

    async fn answer_issues(&self) -> Result<()> {
        let now = crate::now_ms();
        let state = self.inner.store.read();
        let (runs, definitions) = (&state.runs, &state.definitions);
        let owed: Vec<(String, Answer)> = {
            let saved = lock(&self.inner.issues.saved);
            runs.iter()
                .filter(|r| r.view.started_at.is_some())
                .filter(|r| definitions.contains_key(&r.view.automation_id))
                .filter(|r| !saved.answers.contains_key(&r.view.id))
                .filter_map(|r| Some((r.view.id.clone(), answer_for(r)?)))
                .collect()
        };
        // Kept while the run is, so an answered one isn't owed again.
        let keep = |id: &str, a: &Answer| {
            definitions.contains_key(&a.automation_id)
                && (now - a.created_at < ANSWER_FOR_MS || runs.iter().any(|r| r.view.id == *id))
        };
        let old = lock(&self.inner.issues.saved)
            .answers
            .iter()
            .any(|(id, a)| !keep(id, a));
        if !owed.is_empty() || old {
            self.inner.issues.update(|saved| {
                saved.answers.extend(owed);
                saved.answers.retain(|id, a| keep(id, a));
                lock(&self.inner.issues.read_to).retain(|id, _| saved.answers.contains_key(id));
            })?;
        }
        let due: Vec<(String, Answer, IssueTrigger)> = lock(&self.inner.issues.saved)
            .answers
            .iter()
            .filter(|(_, a)| a.next_at <= now)
            .filter_map(|(id, a)| {
                let rules = a.rules_now(definitions.get(&a.automation_id))?;
                a.open(&rules, now).then(|| (id.clone(), a.clone(), rules))
            })
            .collect();
        for (run, mut answer, rules) in due {
            let before = answer.clone();
            answer.problem = None;
            let pending = match self.answer(&run, &mut answer, &rules).await {
                Ok(pending) => pending,
                Err(error) => {
                    tracing::info!(%run, %error, "issue answer will retry");
                    answer.problem = Some(error.into());
                    true
                }
            };
            answer.failures = match pending {
                true => (answer.failures + 1).min(8),
                false => 0,
            };
            if pending {
                self.forget_tracker(answer.tracker).await;
            }
            let changed = answer != before;
            let busy = runs
                .iter()
                .any(|r| r.view.id == run && !r.view.status.terminal())
                || self.inner.sessions.turn_in_flight(&answer.chat_id);
            answer.next_at = crate::now_ms()
                + match pending || changed || busy {
                    true => wait(answer.failures),
                    false => IDLE_MS,
                };
            if changed {
                self.inner.issues.update(|saved| {
                    saved.answers.insert(run, answer);
                })?;
            } else {
                lock(&self.inner.issues.saved).answers.insert(run, answer);
            }
        }
        Ok(())
    }
    /// Do what is left for one issue. Every step stands alone: one the tracker
    /// refuses doesn't hold up the others. True while a refused one is retried.
    async fn answer(
        &self,
        run: &str,
        answer: &mut Answer,
        rules: &IssueTrigger,
    ) -> std::result::Result<bool, TrackerError> {
        // Each step is saved as soon as it is done, so a restart or a later
        // failure doesn't repeat it.
        let save = |answer: &Answer| {
            let _ = self.inner.issues.update(|saved| {
                saved.answers.insert(run.to_owned(), answer.clone());
            });
        };
        let mut pending = false;
        if !answer.announced {
            answer.announced = !rules.comment || {
                let text = "Zuse started work on this issue.";
                let result = self.comment_once(answer, text, text).await;
                answer.settle(COMMENT.into(), result)?
            };
            pending |= !answer.announced;
            save(answer);
        }
        if !answer.started {
            answer.started = match &rules.start_status {
                None => true,
                Some(status) => {
                    let result = self.move_issue(answer, status).await;
                    answer.settle(move_to(status), result)?
                }
            };
            pending |= !answer.started;
            save(answer);
        }
        let opened = self.pull_requests_of(run, &answer.chat_id);
        let mut all_reported = true;
        for url in opened.iter().flat_map(|(_, urls)| urls) {
            if answer.pull_requests.contains(url) {
                continue;
            }
            let over = !rules.comment || {
                let text = format!("Zuse opened a pull request for this issue: {url}");
                let result = self.comment_once(answer, &text, url).await;
                answer.settle(COMMENT.into(), result)?
            };
            if over {
                answer.pull_requests.push(url.clone());
                save(answer);
            }
            all_reported &= over;
        }
        pending |= !all_reported;
        let any = !answer.pull_requests.is_empty() || !all_reported;
        if any && !answer.reviewed {
            answer.reviewed = match &rules.review_status {
                None => true,
                Some(status) => {
                    let result = self.move_issue(answer, status).await;
                    answer.settle(move_to(status), result)?
                }
            };
            pending |= !answer.reviewed;
            save(answer);
        }
        if let Some((cursor, _)) = opened.filter(|_| all_reported) {
            lock(&self.inner.issues.read_to).insert(run.to_owned(), cursor);
        }
        Ok(pending)
    }
    async fn move_issue(
        &self,
        answer: &Answer,
        status: &str,
    ) -> std::result::Result<(), TrackerError> {
        self.tracker(answer.tracker)
            .await?
            .set_status(&answer.key, &answer.site, status)
            .await
    }
    /// A comment whose reply was lost must not be posted again; `mark` is what
    /// gives it away on the issue.
    async fn comment_once(
        &self,
        answer: &Answer,
        text: &str,
        mark: &str,
    ) -> std::result::Result<(), TrackerError> {
        let tracker = self.tracker(answer.tracker).await?;
        let site = Some(answer.site.as_str()).filter(|site| !site.is_empty());
        if answer.failures > 0 {
            let issue = tracker.issue(&answer.key, site).await?;
            if issue.comments.iter().any(|c| c.body.contains(mark)) {
                return Ok(());
            }
        }
        tracker.comment(&answer.key, &answer.site, text).await
    }
    /// Pull requests the run's chat opened, and the journal position they were
    /// read at. An unmoved journal is not read again; pull requests opened with
    /// the app's own button never show up there and are always looked up.
    fn pull_requests_of(&self, run: &str, chat: &str) -> Option<(u64, Vec<String>)> {
        if chat.is_empty() {
            return None;
        }
        let sessions = &self.inner.sessions;
        let cursor = sessions.journal_cursor(chat).ok()?;
        let mut urls = match lock(&self.inner.issues.read_to).get(run) == Some(&cursor) {
            true => vec![],
            false => sessions
                .pull_requests_since(chat, &format!("automation-message:{run}"))
                .ok()??,
        };
        // A chat that several issues continue doesn't say which one they are for.
        let shared = lock(&self.inner.issues.saved)
            .answers
            .iter()
            .any(|(id, answer)| id != run && answer.chat_id == chat);
        let links = self.inner.issues.services.get();
        for owned in links
            .and_then(|s| s.links.as_ref())
            .filter(|_| !shared)
            .map(|links| links.owned(Some(chat)))
            .unwrap_or_default()
        {
            if !urls.contains(&owned.url) {
                urls.push(owned.url);
            }
        }
        Some((cursor, urls))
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
        announced: false,
        started: false,
        reviewed: false,
        pull_requests: vec![],
        refused: BTreeMap::new(),
        failures: 0,
        next_at: 0,
        problem: None,
    })
}
