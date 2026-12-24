//! Budgets on this computer: what the workspace, this member and each Intern
//! have spent, and whether a new turn may start (`zuse_protocol::budget`).
//!
//! Spend is the estimated cost the usage reports already work out from tokens
//! at each model's published price, for chats of this profile only. Use on a
//! subscription counts at the same prices. A shared workspace's budgets live
//! in the cloud: this engine reports what its own chats spent and enforces the
//! last budgets it read, also while offline. Without a shared workspace the
//! budget is this computer's own.
//!
//! Nothing here reads usage until a budget is set.
use crate::cloud::identity::CloudIdentity;
use crate::{DocHost, EngineError, SessionsEngine, WorkspaceHost, usage::Usage};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use zuse_protocol::{SessionStatus, budget::*, methods};

#[cfg(test)]
mod tests;

/// How often a computer whose workspace has a budget checks it.
const CHECK: Duration = Duration::from_secs(60);
/// The same while new turns wait, so a raised budget is noticed soon.
const CHECK_PAUSED: Duration = Duration::from_secs(10);
/// How often a shared workspace without a budget is asked again.
const CHECK_UNSET: Duration = Duration::from_secs(10 * 60);
/// Lets the agent's own usage log land before a finished turn is counted.
const SETTLE: Duration = Duration::from_millis(400);
const DISMISSED_KEPT: usize = 64;
/// How long a measurement stands while turns run. Reading usage walks every
/// agent's logs, so one admission or one scheduler pass reads it once.
const METER_AGE: Duration = Duration::from_secs(2);

/// Estimated cost of one model request in a chat of this computer.
#[derive(Debug, Clone)]
pub(crate) struct Spent {
    pub chat: String,
    pub at: i64,
    /// `None` when the model has no known price.
    pub micros: Option<i64>,
}
type Meter = Arc<
    dyn Fn() -> futures::future::BoxFuture<'static, Result<Vec<Spent>, EngineError>> + Send + Sync,
>;
/// Asks the cloud about a shared workspace's budgets.
type Exchange = Arc<
    dyn Fn(
            &'static str,
            serde_json::Value,
        ) -> futures::future::BoxFuture<'static, Result<serde_json::Value, EngineError>>
        + Send
        + Sync,
>;

/// What decides whether a measurement still stands: spend grows only while a
/// turn or its background work runs.
#[derive(Debug, Clone, PartialEq)]
struct Work {
    running: bool,
    ended: Vec<(String, chrono::DateTime<chrono::Utc>)>,
}
struct Measured {
    at: Instant,
    work: Work,
    rows: Arc<Vec<Spent>>,
}
impl Measured {
    fn stands(&self, work: &Work, age: Duration) -> bool {
        self.work.ended == work.ended
            && if work.running {
                self.at.elapsed() < age
            } else {
                !self.work.running
            }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Saved {
    revision: i64,
    /// The budget of work that belongs to this computer alone.
    workspace: Option<Budget>,
    /// Daily budgets of Interns that live here.
    interns: BTreeMap<String, i64>,
    dismissed: Vec<String>,
    /// Chats with a message waiting for a budget.
    waiting: BTreeSet<String>,
    month: Month,
    /// The shared workspace's budgets as last read from the cloud.
    shared: Option<Shared>,
}
/// This month's spend per chat. A deleted chat keeps what it spent.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Month {
    name: String,
    chats: BTreeMap<String, i64>,
    partial: bool,
}
impl Month {
    fn total(&self) -> i64 {
        self.chats.values().fold(0, |a, b| a.saturating_add(*b))
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Shared {
    status: BudgetStatus,
    /// What `status` already counts from this computer.
    reported_micros: i64,
}

struct Inner {
    path: PathBuf,
    saved: Mutex<Saved>,
    /// One measurement at a time; those who waited share it.
    measuring: tokio::sync::Mutex<()>,
    measured: Mutex<Option<Measured>>,
    status: watch::Sender<BudgetStatus>,
    publishing: Mutex<()>,
    meter: Mutex<Meter>,
    workspace: WorkspaceHost,
    docs: DocHost,
    sessions: SessionsEngine,
    shared: bool,
    exchange: Mutex<Option<Exchange>>,
    /// A cloud computer: the cloud counts and limits its work itself.
    hosted: AtomicBool,
    synced: Mutex<Option<Instant>>,
    wake: Arc<tokio::sync::Notify>,
    task: OnceLock<tokio::task::AbortHandle>,
}
impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(task) = self.task.get() {
            task.abort();
        }
    }
}
#[derive(Clone)]
pub struct Budgets {
    inner: Arc<Inner>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
fn failed(error: impl std::fmt::Display) -> EngineError {
    EngineError::Other(error.to_string())
}

impl Budgets {
    /// `shared`: this profile belongs to a workspace whose budgets the cloud keeps.
    pub fn open(
        root: &std::path::Path,
        shared: bool,
        usage: Usage,
        workspace: WorkspaceHost,
        docs: DocHost,
        sessions: SessionsEngine,
    ) -> Result<Self, EngineError> {
        let path = root.join("budgets-v1.json");
        let saved: Saved = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| EngineError::Other(format!("Cannot read saved budgets: {e}")))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Saved::default(),
            Err(e) => return Err(e.into()),
        };
        let (metered, device) = (workspace.clone(), docs.device_id().to_owned());
        let meter: Meter = Arc::new(move || {
            let (usage, workspace, device) = (usage.clone(), metered.clone(), device.clone());
            Box::pin(async move {
                let records = usage
                    .attributed_now(&workspace, &device)
                    .await
                    .map_err(failed)?;
                Ok(records
                    .into_iter()
                    .map(|r| Spent {
                        chat: r.chat_id,
                        at: r.usage.started_at.timestamp_millis(),
                        micros: r.usage.cost_usd.map(|usd| cost_micros(Some(usd))),
                    })
                    .collect())
            })
        });
        let budgets = Self {
            inner: Arc::new(Inner {
                path,
                saved: Mutex::new(saved),
                measuring: Default::default(),
                measured: Mutex::new(None),
                status: watch::channel(BudgetStatus::empty(chrono::Utc::now())).0,
                publishing: Mutex::new(()),
                meter: Mutex::new(meter),
                workspace,
                docs,
                sessions: sessions.clone(),
                shared,
                exchange: Mutex::new(None),
                hosted: AtomicBool::new(false),
                synced: Mutex::new(None),
                wake: Default::default(),
                task: OnceLock::new(),
            }),
        };
        budgets.publish();
        let gate = Arc::downgrade(&budgets.inner);
        sessions.set_budget_gate(Arc::new(move |chat| {
            let gate = gate.upgrade().map(|inner| Self { inner });
            Box::pin(async move { gate?.refusal(&chat).await })
        }));
        let waiter = Arc::downgrade(&budgets.inner);
        budgets.inner.docs.set_budget_waiter(Arc::new(move |chat| {
            if let Some(inner) = waiter.upgrade() {
                Self { inner }.waits(chat);
            }
        }));
        Ok(budgets)
    }

    pub fn start(&self) {
        if self.inner.task.get().is_some() || tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let weak = Arc::downgrade(&self.inner);
        let wake = self.inner.wake.clone();
        let mut sessions = self.inner.sessions.watch_sessions();
        let task = tokio::spawn(async move {
            let mut changed = false;
            let mut before = None;
            loop {
                let Some(budgets) = weak.upgrade().map(|inner| Self { inner }) else {
                    return;
                };
                if changed {
                    tokio::time::sleep(SETTLE).await;
                }
                // The log of a turn that just ended has landed by now.
                let work = budgets.work();
                if before.as_ref() != Some(&work) && !work.running {
                    budgets.forget();
                }
                before = Some(work);
                if let Err(error) = budgets.check().await {
                    tracing::warn!(%error, "budget check will retry");
                }
                let wait = budgets.next_check();
                drop(budgets);
                changed = tokio::select! {
                    ended = sessions.changed() => {
                        if ended.is_err() { return }
                        true
                    }
                    _ = wake.notified() => false,
                    _ = async {
                        match wait {
                            Some(wait) => tokio::time::sleep(wait).await,
                            None => std::future::pending().await,
                        }
                    } => false,
                };
            }
        });
        let _ = self.inner.task.set(task.abort_handle());
    }

    pub fn stop(&self) {
        if let Some(task) = self.inner.task.get() {
            task.abort();
        }
    }

    pub fn set_cloud_identity(&self, identity: CloudIdentity) {
        self.set_exchange(Arc::new(move |method, params| {
            let identity = identity.clone();
            Box::pin(async move {
                crate::cloud::handle(&identity, method, params)
                    .await
                    .map_err(failed)
            })
        }));
    }
    fn set_exchange(&self, exchange: Exchange) {
        *lock(&self.inner.exchange) = Some(exchange);
        *lock(&self.inner.synced) = None;
        self.inner.wake.notify_one();
    }
    pub fn set_hosted(&self) {
        self.inner.hosted.store(true, Ordering::Release);
    }
    pub fn status(&self) -> BudgetStatus {
        self.inner.status.borrow().clone()
    }
    pub fn watch(&self) -> watch::Receiver<BudgetStatus> {
        self.inner.status.subscribe()
    }

    /// The current budgets with this moment's spend.
    pub async fn read(&self) -> Result<BudgetStatus, EngineError> {
        self.measure().await?;
        // Offline, the last budgets read are the answer.
        if self.shared()
            && let Err(error) = self.sync().await
        {
            tracing::debug!(%error, "budgets not refreshed from the cloud");
        }
        Ok(self.status())
    }

    pub async fn update(&self, update: BudgetsUpdate) -> Result<BudgetStatus, EngineError> {
        if !update.valid() {
            return Err(EngineError::Other(
                "Enter budgets as dollar amounts.".into(),
            ));
        }
        if self.inner.shared {
            let params = serde_json::to_value(&update).map_err(failed)?;
            let status = self.cloud(methods::CLOUD_BUDGETS_UPDATE, params).await?;
            self.keep_shared(status, None)?;
        } else if self.hosted() {
            return Err(EngineError::Other(
                "Change these budgets in the workspace's settings.".into(),
            ));
        } else {
            if !update.members.is_empty() {
                return Err(EngineError::Other(
                    "Member budgets need a shared workspace.".into(),
                ));
            }
            self.save(|saved| {
                if saved.revision != update.expected_revision {
                    return Err(EngineError::Other(
                        "Budgets changed elsewhere. Refresh and try again.".into(),
                    ));
                }
                saved.revision += 1;
                saved.workspace = update.workspace;
                Ok(())
            })?;
        }
        self.check().await?;
        self.inner.wake.notify_one();
        Ok(self.status())
    }

    pub async fn set_intern(
        &self,
        update: InternBudgetUpdate,
    ) -> Result<BudgetStatus, EngineError> {
        if update.per_day_micros.is_some_and(|m| !valid_limit(m)) {
            return Err(EngineError::Other(
                "Enter the limit as a dollar amount.".into(),
            ));
        }
        let known = self.known_interns().map_err(failed)?;
        if update.per_day_micros.is_some() && !known.contains(&update.intern_id) {
            return Err(EngineError::Other("Intern not found.".into()));
        }
        self.save(|saved| {
            match update.per_day_micros {
                Some(micros) => saved.interns.insert(update.intern_id.clone(), micros),
                None => saved.interns.remove(&update.intern_id),
            };
            Ok(())
        })?;
        self.check().await?;
        Ok(self.status())
    }

    pub fn dismiss(&self, id: &str) -> Result<BudgetStatus, EngineError> {
        self.save(|saved| {
            if !saved.dismissed.iter().any(|d| d == id) {
                saved.dismissed.push(id.to_owned());
                let extra = saved.dismissed.len().saturating_sub(DISMISSED_KEPT);
                saved.dismissed.drain(..extra);
            }
            Ok(())
        })?;
        self.publish();
        Ok(self.status())
    }

    /// Why a new turn in `chat` has to wait. A turn that ended counts before
    /// the next one is let in.
    pub async fn refusal(&self, chat: &str) -> Option<String> {
        if !self.limits_turns() {
            return None;
        }
        if let Err(error) = self.measure().await {
            // The last known spend still decides.
            tracing::warn!(%error, "budget spend could not be measured");
        }
        self.refusal_now(chat)
    }
    fn refusal_now(&self, chat: &str) -> Option<String> {
        let status = self.status();
        let intern = self.interns_of(chat);
        let row = status.blocking().or_else(|| {
            status
                .interns
                .iter()
                .find(|row| row.paused() && row.id.as_ref().is_some_and(|id| intern.contains(id)))
        })?;
        Some(reached_message(row, status.can_edit))
    }

    /// Keep `chat` in mind: its queued message goes out when a budget allows.
    pub(crate) fn waits(&self, chat: &str) {
        match self.save(|saved| Ok(saved.waiting.insert(chat.to_owned()))) {
            // The budget may have been raised in the meantime.
            Ok(true) => self.inner.wake.notify_one(),
            Ok(false) => {}
            Err(error) => {
                tracing::warn!(%chat, %error, "a message waiting for a budget needs sending again")
            }
        }
    }

    /// Every chat's estimated costs on this computer. While turns run they
    /// may be `age` old.
    pub(crate) async fn costs(&self, age: Duration) -> Result<Arc<Vec<Spent>>, EngineError> {
        let stands = |work: &Work| {
            lock(&self.inner.measured)
                .as_ref()
                .filter(|last| last.stands(work, age))
                .map(|last| last.rows.clone())
        };
        if let Some(rows) = stands(&self.work()) {
            return Ok(rows);
        }
        let _one = self.inner.measuring.lock().await;
        let work = self.work();
        if let Some(rows) = stands(&work) {
            return Ok(rows);
        }
        let at = Instant::now();
        let meter = lock(&self.inner.meter).clone();
        let rows = Arc::new(meter().await?);
        *lock(&self.inner.measured) = Some(Measured {
            at,
            work,
            rows: rows.clone(),
        });
        Ok(rows)
    }
    fn work(&self) -> Work {
        let sessions = self.inner.sessions.watch_sessions();
        let sessions = sessions.borrow();
        Work {
            running: sessions.iter().any(|session| {
                matches!(
                    session.status,
                    SessionStatus::Working | SessionStatus::AwaitingInput
                ) || session.running_subagents > 0
                    || !session.background_tasks.is_empty()
            }),
            ended: sessions
                .iter()
                .filter_map(|s| Some((s.chat_id.clone(), s.last_completed_turn_at?)))
                .collect(),
        }
    }
    /// Measure again next time.
    pub(crate) fn forget(&self) {
        *lock(&self.inner.measured) = None;
    }

    fn hosted(&self) -> bool {
        self.inner.hosted.load(Ordering::Acquire)
    }
    /// The cloud keeps this workspace's budgets and expects reports. It
    /// counts what its own computers spend by itself.
    fn shared(&self) -> bool {
        self.inner.shared && !self.hosted()
    }
    /// Whether anything is set that could hold a turn back.
    fn limits_turns(&self) -> bool {
        let saved = lock(&self.inner.saved);
        saved.has_budget(self.inner.shared) || !saved.interns.is_empty()
    }

    fn next_check(&self) -> Option<Duration> {
        let status = self.status();
        let saved = lock(&self.inner.saved);
        if !saved.waiting.is_empty() || status.blocking().is_some() {
            Some(CHECK_PAUSED)
        } else if saved.has_budget(self.inner.shared) || !saved.interns.is_empty() {
            Some(CHECK)
        } else {
            self.shared().then_some(CHECK_UNSET)
        }
    }

    /// A finished turn is reported soon; an idle workspace is asked rarely.
    fn sync_due(&self) -> bool {
        let every = match self.next_check() {
            Some(CHECK_UNSET) => CHECK_UNSET,
            _ => CHECK_PAUSED,
        };
        lock(&self.inner.synced).is_none_or(|at| at.elapsed() + SETTLE >= every)
    }

    /// Measure, exchange with the cloud, and let waiting messages go.
    async fn check(&self) -> Result<(), EngineError> {
        self.drop_orphans();
        self.measure().await?;
        // Without a connection the last budgets read stay in force.
        if self.shared()
            && self.sync_due()
            && let Err(error) = self.sync().await
        {
            tracing::debug!(%error, "budgets not refreshed from the cloud");
        }
        self.release().await;
        Ok(())
    }

    async fn measure(&self) -> Result<(), EngineError> {
        if !self.limits_turns() {
            self.publish();
            return Ok(());
        }
        let rows = self.costs(METER_AGE).await?;
        let now = crate::now_ms();
        let (name, start, _) = month(chrono::Utc::now());
        let today = day_start(now);
        let mut chats: BTreeMap<String, i64> = BTreeMap::new();
        let mut days: BTreeMap<String, i64> = BTreeMap::new();
        let mut partial = false;
        for row in rows.iter().filter(|row| row.at >= start.min(today)) {
            let micros = row.micros.unwrap_or(0);
            if row.at >= start {
                partial |= row.micros.is_none();
                let sum = chats.entry(row.chat.clone()).or_default();
                *sum = sum.saturating_add(micros);
            }
            if row.at >= today {
                let sum = days.entry(row.chat.clone()).or_default();
                *sum = sum.saturating_add(micros);
            }
        }
        self.save(|saved| {
            if saved.month.name != name {
                saved.month = Month {
                    name,
                    ..Default::default()
                };
            }
            saved.month.partial = partial;
            saved.month.chats.extend(chats);
            Ok(())
        })?;
        self.publish_with(Some(&days));
        Ok(())
    }

    /// Tell the cloud what this computer spent and read the budgets back.
    /// Spend leaves the computer only while the workspace has a budget.
    async fn sync(&self) -> Result<(), EngineError> {
        *lock(&self.inner.synced) = Some(Instant::now());
        let (has_budget, month, spent) = {
            let saved = lock(&self.inner.saved);
            (
                saved.has_budget(true),
                saved.month.name.clone(),
                saved.month.total(),
            )
        };
        let (current, ..) = zuse_protocol::budget::month(chrono::Utc::now());
        if has_budget && month == current {
            let report = LocalSpend {
                device_id: self.inner.docs.device_id().to_owned(),
                month,
                spent_micros: spent,
            };
            let params = serde_json::to_value(report).map_err(failed)?;
            let status = self
                .cloud(methods::CLOUD_BUDGETS_LOCAL_SPEND, params)
                .await?;
            self.keep_shared(status, Some(spent))?;
        } else {
            let status = self
                .cloud(methods::CLOUD_BUDGETS, serde_json::json!({}))
                .await?;
            let first = !has_budget && status.any();
            self.keep_shared(status, None)?;
            if first {
                // A budget was just set: count this month's use from now on.
                self.measure().await?;
                self.inner.wake.notify_one();
            }
        }
        self.publish();
        Ok(())
    }

    async fn cloud(
        &self,
        method: &'static str,
        params: serde_json::Value,
    ) -> Result<BudgetStatus, EngineError> {
        let exchange = lock(&self.inner.exchange)
            .clone()
            .ok_or_else(|| EngineError::Other("Sign in to read workspace budgets.".into()))?;
        let reply = exchange(method, params).await?;
        serde_json::from_value(reply["data"].clone()).map_err(failed)
    }

    /// `reported`: what the cloud now counts from this computer, when told.
    fn keep_shared(&self, status: BudgetStatus, reported: Option<i64>) -> Result<(), EngineError> {
        self.save(|saved| {
            // An exchange that a change overtook brings back older budgets.
            if saved.shared.as_ref().is_some_and(|shared| {
                shared.status.membership_id == status.membership_id
                    && shared.status.revision > status.revision
            }) {
                return Ok(());
            }
            let before = saved
                .shared
                .as_ref()
                .filter(|shared| shared.status.month == status.month)
                .map_or(0, |shared| shared.reported_micros);
            saved.shared = Some(Shared {
                status,
                reported_micros: reported.unwrap_or(before),
            });
            Ok(())
        })
    }

    fn publish(&self) {
        self.publish_with(None);
    }
    /// `days`: today's spend per chat, when it was just measured.
    fn publish_with(&self, days: Option<&BTreeMap<String, i64>>) {
        // One at a time, or an older read could be the last one sent.
        let _publishing = lock(&self.inner.publishing);
        let now = chrono::Utc::now();
        let saved = lock(&self.inner.saved).clone();
        let mut status = saved.status(self.inner.shared, now);
        let before = self.inner.status.borrow().clone();
        status.interns = saved
            .interns
            .iter()
            .map(|(id, limit)| {
                let chats = self.intern_chats(id);
                let spent = match days {
                    Some(days) => days
                        .iter()
                        .filter(|(chat, _)| chats.contains(*chat))
                        .fold(0, |sum: i64, (_, micros)| sum.saturating_add(*micros)),
                    None => before
                        .interns
                        .iter()
                        .find(|row| row.id.as_ref() == Some(id))
                        .map_or(0, |row| row.spent_micros),
                };
                BudgetRow::new(
                    BudgetScope::Intern,
                    Some(id.clone()),
                    spent,
                    Some(Budget {
                        limit_micros: *limit,
                        at_limit: AtLimit::Pause,
                    }),
                )
            })
            .collect();
        self.inner.status.send_if_modified(|current| {
            let changed = *current != status;
            *current = status;
            changed
        });
    }

    fn known_interns(&self) -> anyhow::Result<HashSet<String>> {
        let Some(store) = self.inner.workspace.intern_store() else {
            return Ok(HashSet::new());
        };
        Ok(store.list()?.into_iter().map(|intern| intern.id).collect())
    }
    /// The limit of a deleted Intern goes with it.
    fn drop_orphans(&self) {
        if lock(&self.inner.saved).interns.is_empty()
            || self.inner.workspace.intern_store().is_none()
        {
            return;
        }
        let dropped = self.known_interns().map_err(failed).and_then(|known| {
            self.save(|saved| {
                saved.interns.retain(|id, _| known.contains(id));
                Ok(())
            })
        });
        if let Err(error) = dropped {
            tracing::warn!(%error, "limits of deleted Interns are kept for now");
        }
    }

    fn intern_chats(&self, id: &str) -> HashSet<String> {
        let Some(intern) = self
            .inner
            .workspace
            .intern_store()
            .and_then(|store| store.get(id).ok())
        else {
            return HashSet::new();
        };
        let device = self.inner.docs.device_id();
        std::iter::once(intern.coordinator_chat_id)
            .chain(intern.previous_coordinator_chats)
            .chain(
                intern
                    .workers
                    .into_iter()
                    .filter(|worker| worker.device_id == device)
                    .map(|worker| worker.chat_id),
            )
            .collect()
    }
    /// The Interns with a budget that `chat` works for.
    fn interns_of(&self, chat: &str) -> Vec<String> {
        let ids: Vec<_> = lock(&self.inner.saved).interns.keys().cloned().collect();
        ids.into_iter()
            .filter(|id| self.intern_chats(id).contains(chat))
            .collect()
    }

    /// Send the messages that waited, now that their budgets allow it.
    async fn release(&self) {
        let waiting = lock(&self.inner.saved).waiting.clone();
        let ready: Vec<String> = waiting
            .into_iter()
            .filter(|chat| self.refusal_now(chat).is_none())
            .collect();
        if ready.is_empty() {
            return;
        }
        let cleared = self.save(|saved| {
            for chat in &ready {
                saved.waiting.remove(chat);
            }
            Ok(())
        });
        if let Err(error) = cleared {
            tracing::warn!(%error, "sent messages stay marked as waiting for a budget");
        }
        for chat in ready {
            match self.inner.docs.open_local(&chat) {
                Ok(handle) => {
                    let docs = self.inner.docs.clone();
                    tokio::spawn(async move { docs.drain_queue(&handle).await });
                }
                Err(error) => tracing::warn!(%chat, %error, "a message that waited for a budget"),
            }
        }
    }

    fn save<T>(
        &self,
        change: impl FnOnce(&mut Saved) -> Result<T, EngineError>,
    ) -> Result<T, EngineError> {
        let mut saved = lock(&self.inner.saved);
        let mut next = saved.clone();
        let value = change(&mut next)?;
        if next == *saved {
            return Ok(value);
        }
        let bytes = serde_json::to_vec(&next).map_err(failed)?;
        let parent = self.inner.path.parent().unwrap_or(&self.inner.path);
        std::fs::create_dir_all(parent)?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        std::io::Write::write_all(&mut file, &bytes)?;
        file.persist(&self.inner.path).map_err(|e| e.error)?;
        *saved = next;
        Ok(value)
    }

    #[cfg(test)]
    fn set_meter(&self, meter: Meter) {
        *lock(&self.inner.meter) = meter;
    }
    /// A monthly budget of `dollars` that pauses new work, with the dollars
    /// spent read from `spent`.
    #[cfg(test)]
    pub(crate) async fn pause_at(&self, dollars: i64, spent: Arc<std::sync::atomic::AtomicI64>) {
        const DOLLAR: i64 = 1_000_000;
        self.set_meter(Arc::new(move || {
            let row = Spent {
                chat: "spender".into(),
                at: crate::now_ms(),
                micros: Some(spent.load(Ordering::SeqCst) * DOLLAR),
            };
            Box::pin(async move { Ok(vec![row]) })
        }));
        self.forget();
        self.update(BudgetsUpdate {
            expected_revision: self.status().revision,
            workspace: Some(Budget {
                limit_micros: dollars * DOLLAR,
                at_limit: AtLimit::Pause,
            }),
            members: vec![],
        })
        .await
        .unwrap();
    }

    /// Every later reading waits for a permit, then finds nothing spent.
    #[cfg(test)]
    pub(crate) async fn pause_next_reading(&self) -> Arc<tokio::sync::Semaphore> {
        let read = Arc::new(tokio::sync::Semaphore::new(0));
        let may_end = read.clone();
        // One under way must not count as the next.
        let _one = self.inner.measuring.lock().await;
        self.set_meter(Arc::new(move || {
            let may_end = may_end.clone();
            Box::pin(async move {
                may_end.acquire().await.unwrap().forget();
                Ok(vec![Spent {
                    chat: "spender".into(),
                    at: crate::now_ms(),
                    micros: Some(0),
                }])
            })
        }));
        self.forget();
        read
    }

    /// Whether a message of `chat` waits for a budget.
    #[cfg(test)]
    pub(crate) fn holds(&self, chat: &str) -> bool {
        lock(&self.inner.saved).waiting.contains(chat)
    }
}

impl Saved {
    fn has_budget(&self, shared: bool) -> bool {
        if shared {
            self.shared
                .as_ref()
                .is_some_and(|shared| shared.status.any())
        } else {
            self.workspace.is_some()
        }
    }
    fn status(&self, shared: bool, now: chrono::DateTime<chrono::Utc>) -> BudgetStatus {
        let mut status = BudgetStatus::empty(now);
        let here = if self.month.name == status.month {
            self.month.total()
        } else {
            0
        };
        if !shared {
            status.revision = self.revision;
            status.workspace = BudgetRow::new(BudgetScope::Workspace, None, here, self.workspace);
            status.partial = self.month.partial && here > 0;
            status.settle(&self.dismissed);
            return status;
        }
        let Some(last) = &self.shared else {
            status.local = false;
            status.can_edit = false;
            return status;
        };
        let (month, resets_at) = (status.month, status.resets_at);
        status = last.status.clone();
        // Spend here since the last report, or a new month nobody reported yet.
        let mut counted = last.reported_micros;
        if status.month != month {
            status.month = month;
            status.resets_at = resets_at;
            status.workspace.spent_micros = 0;
            for row in &mut status.members {
                row.spent_micros = 0;
            }
            counted = 0;
        }
        let more = here.saturating_sub(counted).max(0);
        status.workspace.spent_micros = status.workspace.spent_micros.saturating_add(more);
        let me = status.membership_id.clone();
        if let Some(mine) = status
            .members
            .iter_mut()
            .find(|row| me.is_some() && row.id == me)
        {
            mine.spent_micros = mine.spent_micros.saturating_add(more);
        }
        status.partial |= self.month.partial;
        status.settle(&self.dismissed);
        status
    }
}

/// Why work stopped and who can start it again.
fn reached_message(row: &BudgetRow, can_edit: bool) -> String {
    let limit = amount(row.limit_micros.unwrap_or_default());
    match (row.scope, can_edit) {
        (BudgetScope::Intern, _) => format!(
            "This Intern reached its spend limit of {limit} a day. Raise it on the Intern's page, or wait until tomorrow."
        ),
        (scope, can_edit) => {
            let which = if scope == BudgetScope::Workspace {
                "The workspace"
            } else {
                "You"
            };
            let next = if can_edit {
                "Raise it in Settings."
            } else {
                "Ask a workspace owner or admin to raise it."
            };
            format!("{which} reached the monthly budget of {limit}. {next}")
        }
    }
}
