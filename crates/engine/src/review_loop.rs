//! The review loop: a writer's change is reviewed by a second model in its own
//! conversation of the same thread, and blocking findings go back to the
//! writer, up to a round limit (`internal-docs/review-loop.md`).
//!
//! One task owns every loop. It wakes on session changes, reads what the
//! transcripts say happened, and asks [`machine`] what follows. Each step is
//! saved before it is carried out and uses fixed message ids, so a restart in
//! the middle repeats a step at most into the same message.
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, watch};
use tokio_util::sync::CancellationToken;
use zuse_doc::{SessionCommandPayload, SessionCommandStatus};
use zuse_model::{MessagePart, MessageRole, MessageStatus, SessionMessageEntry};
use zuse_protocol::review_loop::{
    ReviewLoopPhase, ReviewLoopSettings, ReviewLoopStatus, ReviewRound, ReviewState, Reviewer,
    can_review,
};
use zuse_protocol::slack::MessageSource;
use zuse_protocol::{Chat, ChatConfig, HarnessId, SandboxLevel, Session};

use crate::{
    ChatRuntime, CheckoutDiffSync, DocHost, EngineError, HarnessRegistry, Repos, SessionsEngine,
    WorkspaceHost,
};
use machine::{Action, Event, Position, Stage, step};

mod machine;
mod prompt;
#[cfg(test)]
mod tests;

/// How often an active loop is looked at without a session change.
const TICK: Duration = Duration::from_secs(1);
/// How long a turn may be missing before the loop gives up on it: a restart
/// resumes an interrupted turn well within this.
const MISSING_TURN: Duration = Duration::from_secs(60);
/// How long after a restart a cut-short turn gets to be resumed on its own
/// before the loop starts its review again.
const RESUME_WINDOW: Duration = if cfg!(test) {
    Duration::from_millis(300)
} else {
    Duration::from_secs(10)
};
/// Issuer of the reviewer's turns (see `DocHost::admit_computer_command`).
pub(crate) const TURN_ISSUER: &str = "review:";
/// The end of the note crash recovery leaves on a turn it is about to resume.
const RESUMING: &str = "resuming";

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Record {
    chat_id: String,
    settings: ReviewLoopSettings,
    #[serde(default)]
    at: Position,
    /// The last writer turn looked at (its final assistant entry).
    #[serde(default)]
    seen_turn: Option<String>,
    #[serde(default)]
    reviewer_chat_id: Option<String>,
    /// The writer's last entry when the current step began; anything newer
    /// means the person wrote.
    #[serde(default)]
    anchor: Option<String>,
    /// What the person asked for, kept across rounds.
    #[serde(default)]
    request: String,
    /// The reviewer's turn of this round, replayed under the same id.
    #[serde(default)]
    review_command: Option<zuse_doc::SessionCommandEntry>,
    /// Times this round's review was started again after a restart.
    #[serde(default)]
    restarts: u32,
    /// The writer's message with this round's findings.
    #[serde(default)]
    hand_back: Option<HandBack>,
    /// This round's transcript row.
    #[serde(default)]
    row: Option<Row>,
    /// Who reviews when nobody chose, as last worked out.
    #[serde(default)]
    automatic: Option<Reviewer>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct HandBack {
    id: String,
    prompt: String,
    shown: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Row {
    id: String,
    round: ReviewRound,
}

impl Record {
    fn new(chat_id: &str, settings: ReviewLoopSettings) -> Self {
        Self {
            chat_id: chat_id.into(),
            settings,
            at: Position::default(),
            seen_turn: None,
            reviewer_chat_id: None,
            anchor: None,
            request: String::new(),
            review_command: None,
            restarts: 0,
            hand_back: None,
            row: None,
            automatic: None,
        }
    }

    fn active(&self) -> bool {
        self.at.stage != Stage::Idle
    }

    fn status(&self) -> ReviewLoopStatus {
        ReviewLoopStatus {
            chat_id: self.chat_id.clone(),
            settings: self.settings.clone(),
            phase: match self.at.stage {
                Stage::Idle => ReviewLoopPhase::Idle,
                Stage::Checking | Stage::Reviewing => ReviewLoopPhase::Reviewing,
                Stage::Fixing => ReviewLoopPhase::Fixing,
            },
            round: self.at.round,
            automatic_reviewer: self.automatic.clone(),
            reviewer_chat_id: self.reviewer_chat_id.clone(),
            unavailable: None,
        }
    }
}

/// The saved default, and since when: it covers chats created after that.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Defaults {
    settings: ReviewLoopSettings,
    since: Option<chrono::DateTime<chrono::Utc>>,
}

struct Store {
    db: rusqlite::Connection,
    records: HashMap<String, Record>,
    defaults: Defaults,
}

impl Store {
    fn open(path: &Path) -> Result<Self, EngineError> {
        let db = rusqlite::Connection::open(path).map_err(other)?;
        db.busy_timeout(Duration::from_secs(5)).map_err(other)?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;
             CREATE TABLE IF NOT EXISTS review_loops (chat_id TEXT PRIMARY KEY, state TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS review_loop_defaults (id INTEGER PRIMARY KEY CHECK(id=1), state TEXT NOT NULL);",
        )
        .map_err(other)?;
        // One unreadable record must not cost the others.
        let records = db
            .prepare("SELECT state FROM review_loops")
            .and_then(|mut query| {
                query
                    .query_map([], |row| row.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()
            })
            .map_err(other)?
            .iter()
            .filter_map(|json| serde_json::from_str::<Record>(json).ok())
            .map(|record| (record.chat_id.clone(), record))
            .collect();
        let defaults = db
            .query_row(
                "SELECT state FROM review_loop_defaults WHERE id=1",
                [],
                |row| row.get::<_, String>(0),
            )
            .ok()
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default();
        Ok(Self {
            db,
            records,
            defaults,
        })
    }

    fn save(&mut self, record: Record) -> Result<(), EngineError> {
        let json = serde_json::to_string(&record).map_err(other)?;
        self.db
            .execute(
                "INSERT INTO review_loops(chat_id,state) VALUES(?1,?2) ON CONFLICT(chat_id) DO UPDATE SET state=excluded.state",
                [&record.chat_id, &json],
            )
            .map_err(other)?;
        self.records.insert(record.chat_id.clone(), record);
        Ok(())
    }

    fn forget(&mut self, chat: &str) -> Result<(), EngineError> {
        self.db
            .execute("DELETE FROM review_loops WHERE chat_id=?1", [chat])
            .map_err(other)?;
        self.records.remove(chat);
        Ok(())
    }

    fn save_defaults(&mut self, defaults: Defaults) -> Result<(), EngineError> {
        let json = serde_json::to_string(&defaults).map_err(other)?;
        self.db
            .execute(
                "INSERT INTO review_loop_defaults(id,state) VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET state=excluded.state",
                [json],
            )
            .map_err(other)?;
        self.defaults = defaults;
        Ok(())
    }
}

struct Inner {
    store: Mutex<Store>,
    updates: watch::Sender<Vec<ReviewLoopStatus>>,
    workspace: WorkspaceHost,
    docs: DocHost,
    sessions: SessionsEngine,
    diffs: CheckoutDiffSync,
    repos: Repos,
    registry: Arc<HarnessRegistry>,
    chats: ChatRuntime,
    /// Held for every step and every request, so a Stop never lands between
    /// a step's decision and its effect.
    turn: tokio::sync::Mutex<()>,
    wake: Arc<Notify>,
    /// Since when an active loop's turn has been missing (see [`MISSING_TURN`]).
    missing: Mutex<HashMap<String, Instant>>,
    /// Loops that were active when this engine started, until their turn is
    /// accounted for: quitting ends a turn just as a person's Stop does.
    carried: Mutex<HashMap<String, Instant>>,
    shutdown: CancellationToken,
}

#[derive(Clone)]
pub struct ReviewLoops {
    inner: Arc<Inner>,
}

/// How the turn answering one message stands.
enum Turn {
    /// The message is not in the transcript yet.
    Absent,
    Running,
    /// Not running and unanswered, or cut short by a restart that resumes it.
    Missing,
    Done(String),
    Failed(String),
    Stopped,
}

impl ReviewLoops {
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        root: &Path,
        workspace: WorkspaceHost,
        docs: DocHost,
        sessions: SessionsEngine,
        diffs: CheckoutDiffSync,
        repos: Repos,
        registry: Arc<HarnessRegistry>,
        chats: ChatRuntime,
    ) -> Result<Self, EngineError> {
        let store = Store::open(&root.join("review-loops.sqlite"))?;
        let carried = store
            .records
            .values()
            .filter(|r| r.active())
            .map(|r| (r.chat_id.clone(), Instant::now()))
            .collect();
        Ok(Self {
            inner: Arc::new(Inner {
                updates: watch::channel(statuses(&store)).0,
                store: Mutex::new(store),
                workspace,
                docs,
                sessions,
                diffs,
                repos,
                registry,
                chats,
                turn: tokio::sync::Mutex::new(()),
                wake: Arc::default(),
                missing: Mutex::default(),
                carried: Mutex::new(carried),
                shutdown: CancellationToken::new(),
            }),
        })
    }

    pub fn start(&self) {
        let weak = Arc::downgrade(&self.inner);
        let cancel = self.inner.shutdown.clone();
        let wake = self.inner.wake.clone();
        let mut sessions = self.inner.sessions.watch_sessions();
        tokio::spawn(async move {
            let completed = |rows: &[Session]| -> HashMap<String, Option<String>> {
                rows.iter()
                    .map(|s| (s.chat_id.clone(), s.last_completed_turn.clone()))
                    .collect()
            };
            let mut seen = completed(&sessions.borrow_and_update());
            // Chats whose writer finished a turn nobody looked at yet.
            let mut finished = HashSet::new();
            loop {
                let Some(inner) = weak.upgrade() else { return };
                let service = Self { inner };
                for chat in service.due(&finished) {
                    if cancel.is_cancelled() {
                        return;
                    }
                    let _turn = service.inner.turn.lock().await;
                    if let Err(error) = service.advance(&chat).await {
                        tracing::warn!(chat = %chat, %error, "review loop step failed");
                        service.fail(&chat, &error.to_string());
                    }
                }
                finished.retain(|chat| service.held_back(chat));
                let busy =
                    !finished.is_empty() || service.store().records.values().any(Record::active);
                // Waiting must not keep a retired engine alive.
                drop(service);
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    _ = wake.notified() => {}
                    _ = tokio::time::sleep(TICK), if busy => {}
                    changed = sessions.changed() => if changed.is_err() { return },
                }
                for (chat, turn) in completed(&sessions.borrow_and_update()) {
                    if turn.is_some() && seen.insert(chat.clone(), turn.clone()) != Some(turn) {
                        finished.insert(chat);
                    }
                }
            }
        });
    }

    pub fn shutdown(&self) {
        self.inner.shutdown.cancel();
    }

    pub fn subscribe(&self) -> watch::Receiver<Vec<ReviewLoopStatus>> {
        self.inner.updates.subscribe()
    }

    /// Active loops, and enabled ones whose writer just finished.
    fn due(&self, finished: &HashSet<String>) -> Vec<String> {
        let mut due: Vec<String> = self
            .store()
            .records
            .values()
            .filter(|r| r.active())
            .map(|r| r.chat_id.clone())
            .collect();
        for chat in finished {
            if !due.contains(chat) && self.adopt(chat).is_some_and(|r| r.settings.enabled) {
                due.push(chat.clone());
            }
        }
        due
    }

    /// A finished turn waits while something the person sent is still to run:
    /// that starts a turn of its own, or is withdrawn.
    fn held_back(&self, chat: &str) -> bool {
        self.record(chat)
            .is_some_and(|r| r.settings.enabled && !r.active())
            && !self.inner.sessions.turn_in_flight(chat)
            && !self.settled(chat)
    }

    /// The chat's loop; a new chat without one takes the saved default.
    fn adopt(&self, chat_id: &str) -> Option<Record> {
        if let Some(record) = self.store().records.get(chat_id) {
            return Some(record.clone());
        }
        let defaults = self.store().defaults.clone();
        let chat = self.inner.workspace.chat(chat_id).ok()??;
        let covered = defaults.settings.enabled
            && defaults.since.is_some_and(|since| {
                // Chats keep whole milliseconds.
                chat.created_at.timestamp_millis() >= since.timestamp_millis()
            })
            && self.refusal(&chat).is_none()
            && !self.started_by_automation(chat_id);
        if !covered {
            return None;
        }
        let record = Record::new(chat_id, defaults.settings);
        self.commit(record.clone()).ok()?;
        Some(record)
    }

    /// Scheduled work keeps to what its schedule asked for.
    fn started_by_automation(&self, chat_id: &str) -> bool {
        self.entries(chat_id).is_ok_and(|entries| {
            entries
                .iter()
                .any(|e| e.role == MessageRole::User && e.id.starts_with("automation-message:"))
        })
    }

    /// Why this chat can't have a loop at all.
    fn refusal(&self, chat: &Chat) -> Option<&'static str> {
        let inner = &self.inner;
        if inner.docs.canonical_cloud_commands() {
            return Some("Not available in cloud chats");
        }
        if self.is_reviewer(&chat.id) {
            return Some("This conversation is the reviewer");
        }
        if !chat.is_top_level() || inner.sessions.intern_chat(&chat.id) {
            return Some("Not available in this chat");
        }
        if chat.archived || !inner.workspace.is_host(&chat.id) {
            return Some("This chat isn't active on this computer");
        }
        None
    }

    fn is_reviewer(&self, chat: &str) -> bool {
        self.store()
            .records
            .values()
            .any(|r| r.reviewer_chat_id.as_deref() == Some(chat))
    }

    async fn unavailable(&self, chat: &Chat) -> Option<String> {
        if let Some(reason) = self.refusal(chat) {
            return Some(reason.into());
        }
        // A chat that has not run yet may not have its worktree.
        let cwd = chat.cwd.as_deref()?;
        let git = self.inner.repos.checkout_identity(Path::new(cwd)).await;
        git.is_err().then(|| "Needs a Git project".into())
    }

    /// The chat's loop as clients show it. Saves nothing unless the default
    /// covers the chat.
    pub async fn observe(&self, chat_id: &str) -> Result<ReviewLoopStatus, EngineError> {
        let chat = self.chat(chat_id)?;
        let record = self
            .adopt(chat_id)
            .unwrap_or_else(|| Record::new(chat_id, ReviewLoopSettings::default()));
        let mut status = record.status();
        status.unavailable = self.unavailable(&chat).await;
        status.automatic_reviewer = self.automatic_reviewer(&chat).await;
        Ok(status)
    }

    pub async fn set(
        &self,
        chat_id: &str,
        settings: ReviewLoopSettings,
    ) -> Result<ReviewLoopStatus, EngineError> {
        let settings = settings.clamped();
        let chat = self.chat(chat_id)?;
        if settings.enabled {
            if let Some(reason) = self.unavailable(&chat).await {
                return Err(other(reason));
            }
            check_reviewer(&settings)?;
        }
        let automatic = self.automatic_reviewer(&chat).await;
        let _turn = self.inner.turn.lock().await;
        let mut record = self
            .adopt(chat_id)
            .unwrap_or_else(|| Record::new(chat_id, ReviewLoopSettings::default()));
        if settings.enabled && !record.settings.enabled {
            // Only turns finished from now on are reviewed. A running one
            // still counts: it has not finished.
            record.seen_turn = if self.inner.sessions.turn_in_flight(chat_id) {
                None
            } else {
                last_reply(&self.entries(chat_id)?).map(|e| e.id.clone())
            };
        }
        let stop = !settings.enabled && record.active();
        record.settings = settings;
        record.automatic = automatic;
        self.commit(record)?;
        if stop {
            self.apply(chat_id, Event::Stop, None).await?;
        }
        self.status(chat_id)
    }

    /// End what the loop is doing now; the next change is reviewed again.
    pub async fn stop(&self, chat_id: &str) -> Result<ReviewLoopStatus, EngineError> {
        let _turn = self.inner.turn.lock().await;
        self.apply(chat_id, Event::Stop, None).await?;
        self.status(chat_id)
    }

    pub fn defaults(&self) -> ReviewLoopSettings {
        self.store().defaults.settings.clone()
    }

    /// Covers chats created from now on; existing ones keep their choice.
    pub fn set_defaults(
        &self,
        settings: ReviewLoopSettings,
    ) -> Result<ReviewLoopSettings, EngineError> {
        let settings = settings.clamped();
        check_reviewer(&settings)?;
        let mut store = self.store();
        let since = if settings.enabled && store.defaults.settings.enabled {
            store.defaults.since
        } else {
            Some(chrono::Utc::now())
        };
        store.save_defaults(Defaults {
            settings: settings.clone(),
            since,
        })?;
        Ok(settings)
    }

    /// Another agent this computer offers, else another model of the writer's.
    async fn automatic_reviewer(&self, chat: &Chat) -> Option<Reviewer> {
        let registry = self.inner.registry.clone();
        let (harness, model) = match &chat.config {
            Some(config) => (config.harness, config.model.clone()),
            None => (self.inner.docs.harness_for(&chat.id), None),
        };
        let agents = tokio::task::spawn_blocking(move || registry.enabled_set())
            .await
            .unwrap_or_default();
        if let Some(agent) = agents
            .into_iter()
            .find(|id| *id != harness && *id != HarnessId::Mock && can_review(*id))
        {
            return Some(Reviewer {
                harness: agent,
                model: None,
                reasoning: None,
            });
        }
        if !can_review(harness) {
            return None;
        }
        let models = tokio::time::timeout(
            Duration::from_secs(10),
            self.inner.registry.discover_models(harness),
        )
        .await
        .ok()?
        .ok()?;
        let (models, _) = self.inner.registry.split_model_prefs(harness, models);
        // Without a chosen model the writer runs the agent's default, which
        // leads its list.
        let writer = model.or_else(|| models.first().map(|m| m.id.clone()));
        let other = models.into_iter().find(|m| Some(&m.id) != writer.as_ref());
        Some(Reviewer {
            harness,
            model: other.map(|m| m.id).or(writer),
            reasoning: None,
        })
    }

    // --- Steps ---

    /// Look at the chat and take every step that is due. The caller holds
    /// `turn`.
    async fn advance(&self, chat_id: &str) -> Result<(), EngineError> {
        // Each pass takes at most one transition; a loop never takes more
        // than a few in a row without a turn in between.
        for _ in 0..4 {
            let Some(record) = self.record(chat_id) else {
                return Ok(());
            };
            let chat = match self.inner.workspace.chat(chat_id)? {
                Some(chat) => chat,
                None => {
                    let mut store = self.store();
                    store.forget(chat_id)?;
                    self.inner.updates.send_replace(statuses(&store));
                    return Ok(());
                }
            };
            if chat.archived || !self.inner.workspace.is_host(chat_id) {
                return self.apply(chat_id, Event::Stop, None).await;
            }
            let Some((event, review)) = self.observe_event(&record).await? else {
                return Ok(());
            };
            // A shutdown ends the turns too; the next start reads them.
            if self.inner.shutdown.is_cancelled() {
                return Ok(());
            }
            self.missing().remove(chat_id);
            lock(&self.inner.carried).remove(chat_id);
            self.apply(chat_id, event, review).await?;
            if self.record(chat_id).as_ref() == Some(&record) {
                return Ok(());
            }
        }
        self.inner.wake.notify_one();
        Ok(())
    }

    /// What happened since the last step, if anything did.
    async fn observe_event(
        &self,
        record: &Record,
    ) -> Result<Option<(Event, Option<prompt::Review>)>, EngineError> {
        let chat_id = record.chat_id.as_str();
        let entries = self.entries(chat_id)?;
        let writing = self.inner.sessions.turn_in_flight(chat_id);
        let person_wrote =
            || writing || newest(&entries) != record.anchor.as_deref() || !self.settled(chat_id);
        let event = match record.at.stage {
            Stage::Idle => {
                if writing || !self.settled(chat_id) || !record.settings.enabled {
                    return Ok(None);
                }
                let Some(reply) = last_reply(&entries) else {
                    return Ok(None);
                };
                if Some(&reply.id) == record.seen_turn.as_ref()
                    || reply.status != Some(MessageStatus::Complete)
                    || error_of(reply).is_some()
                {
                    return Ok(None);
                }
                Event::TurnDone {
                    answers_findings: answers(&entries, record),
                }
            }
            Stage::Checking => {
                if person_wrote() {
                    Event::PersonWrote
                } else {
                    // Read in `apply`'s ReadDiff; reached only after a restart.
                    return Ok(Some((self.read_diff(record).await?, None)));
                }
            }
            Stage::Reviewing => {
                if person_wrote() {
                    return Ok(Some((Event::PersonWrote, None)));
                }
                let (Some(reviewer), Some(command)) =
                    (&record.reviewer_chat_id, &record.review_command)
                else {
                    return Ok(Some((Event::ReviewFailed, None)));
                };
                if self.inner.workspace.chat(reviewer)?.is_none() {
                    self.explain(chat_id, "its conversation was deleted")?;
                    return Ok(Some((Event::ReviewFailed, None)));
                }
                match self.turn(reviewer, message_id(command))? {
                    Turn::Running => return Ok(None),
                    Turn::Stopped | Turn::Failed(_) if self.carried(chat_id) => {
                        if self.resumes_soon(chat_id) {
                            return Ok(None);
                        }
                        lock(&self.inner.carried).remove(chat_id);
                        let mut record = record.clone();
                        record.restarts += 1;
                        self.start_review(record).await?;
                        return Ok(None);
                    }
                    Turn::Absent | Turn::Missing => {
                        if let Some(reason) = self.refused(reviewer, &command.id)? {
                            self.explain(chat_id, &reason)?;
                            Event::ReviewFailed
                        } else if self.gone(chat_id) {
                            self.explain(chat_id, "the reviewer didn't answer")?;
                            Event::ReviewFailed
                        } else {
                            // Saved but perhaps never sent: the same id makes
                            // sending again harmless.
                            self.send_review(record).await?;
                            return Ok(None);
                        }
                    }
                    Turn::Failed(reason) => {
                        self.explain(chat_id, &reason)?;
                        Event::ReviewFailed
                    }
                    Turn::Stopped => Event::Stop,
                    Turn::Done(text) => match prompt::read_review(&text) {
                        Some(review) => {
                            let blocking = !review.blocking.is_empty();
                            return Ok(Some((Event::Reviewed { blocking }, Some(review))));
                        }
                        None => {
                            self.explain(chat_id, "the reviewer gave no verdict")?;
                            Event::ReviewFailed
                        }
                    },
                }
            }
            Stage::Fixing => {
                let Some(hand_back) = &record.hand_back else {
                    return Ok(Some((Event::Stop, None)));
                };
                match self.turn(chat_id, &hand_back.id)? {
                    Turn::Absent if person_wrote() => Event::PersonWrote,
                    Turn::Absent => {
                        self.send_hand_back(record, hand_back).await?;
                        return Ok(None);
                    }
                    Turn::Running => return Ok(None),
                    Turn::Missing if self.gone(chat_id) => Event::Stop,
                    Turn::Missing => return Ok(None),
                    Turn::Failed(_) | Turn::Stopped if self.resumes_soon(chat_id) => {
                        return Ok(None);
                    }
                    Turn::Failed(_) | Turn::Stopped if answers(&entries, record) => Event::Stop,
                    _ if writing || !self.settled(chat_id) => return Ok(None),
                    _ if answers(&entries, record) => Event::TurnDone {
                        answers_findings: true,
                    },
                    // The person's own turn followed; Idle decides on it.
                    _ => Event::PersonWrote,
                }
            }
        };
        Ok(Some((event, None)))
    }

    /// Take one transition: save it, then carry out its action.
    async fn apply(
        &self,
        chat_id: &str,
        event: Event,
        review: Option<prompt::Review>,
    ) -> Result<(), EngineError> {
        let Some(mut record) = self.record(chat_id) else {
            return Ok(());
        };
        let was = record.at;
        let (at, action) = step(was, record.settings.max_rounds, event);
        record.at = at;
        if let Some(review) = &review
            && let Some(row) = &mut record.row
        {
            row.round.findings = count(&review.blocking);
            row.round.notes = count(&review.notes);
        }
        if let Event::TurnDone { answers_findings } = event {
            let entries = self.entries(chat_id)?;
            record.seen_turn = last_reply(&entries).map(|e| e.id.clone());
            record.anchor = newest(&entries).map(str::to_owned);
            if !answers_findings {
                record.request = last_request(&entries);
                record.row = None;
            }
            record.restarts = 0;
        }
        match action {
            // The next pass of `advance` reads the diff, so a restart does too.
            Action::None | Action::ReadDiff => self.commit(record)?,
            Action::Review => self.start_review(record).await?,
            Action::HandBack => {
                let review = review.unwrap_or_default();
                if let Some(row) = &mut record.row {
                    row.round.state = ReviewState::Findings;
                    let findings = prompt::findings_text(&review.blocking);
                    record.hand_back = Some(HandBack {
                        id: crate::chat_runtime::key(&[&row.id, "findings"]),
                        prompt: prompt::hand_back(&row.round, &findings),
                        shown: findings,
                    });
                }
                self.commit(record.clone())?;
                self.write_row(&record)?;
            }
            Action::End(state) => {
                if let Some(row) = &mut record.row {
                    row.round.state = state;
                    if state == ReviewState::CapReached && was.stage == Stage::Checking {
                        row.round.detail = Some("the writer changed nothing".into());
                    }
                }
                self.commit(record.clone())?;
                self.write_row(&record)?;
                if let Some(review) = review
                    && state == ReviewState::CapReached
                {
                    // Nobody handed these over, and the next message may well
                    // be "fix the rest".
                    self.inner.chats.keep_for_next_turn(
                        chat_id,
                        format!(
                            "A second model reviewed your last change and these problems are left:\n\n{}",
                            prompt::findings_text(&review.blocking)
                        ),
                    );
                }
                if was.stage == Stage::Reviewing
                    && matches!(state, ReviewState::Stopped | ReviewState::Interrupted)
                {
                    self.stop_reviewer(&record).await;
                }
            }
        }
        Ok(())
    }

    async fn read_diff(&self, record: &Record) -> Result<Event, EngineError> {
        Ok(Event::Diff {
            changed: self
                .diff(&record.chat_id)
                .await?
                .is_some_and(|diff| !diff.files.is_empty()),
        })
    }

    async fn diff(&self, chat_id: &str) -> Result<Option<crate::DiffSnapshot>, EngineError> {
        let Some(turn) = self.inner.diffs.turn_snapshot(chat_id) else {
            return Ok(None);
        };
        crate::capture_turn_diff(&self.inner.repos, &turn.root, &turn.tree)
            .await
            .map(Some)
    }

    /// Save this round's review, write its row and send it.
    async fn start_review(&self, mut record: Record) -> Result<(), EngineError> {
        let chat = self.chat(&record.chat_id)?;
        let diff = self
            .diff(&record.chat_id)
            .await?
            .ok_or_else(|| other("The turn's changes are no longer available"))?;
        let reviewer = match &record.settings.reviewer {
            Some(reviewer) => reviewer.clone(),
            None => {
                record.automatic = self.automatic_reviewer(&chat).await;
                record
                    .automatic
                    .clone()
                    .ok_or_else(|| other("No agent here can review"))?
            }
        };
        let reviewer_chat = self.prepare_reviewer(&record, &chat, &reviewer).await?;
        let entries = self.entries(&record.chat_id)?;
        let prompt = prompt::review_request(
            record.at.round,
            record.settings.max_rounds,
            &prompt::Change {
                request: &record.request,
                writer_reply: &last_reply(&entries).map(text_of).unwrap_or_default(),
                files: &diff.files,
                patch: &diff.patch,
                truncated: diff.truncated,
            },
        );
        let turn = record.seen_turn.clone().unwrap_or_default();
        let round = record.at.round.to_string();
        let row = crate::chat_runtime::key(&[&record.chat_id, &turn, &round, "review"]);
        let id = match record.restarts {
            0 => row.clone(),
            n => crate::chat_runtime::key(&[&row, &n.to_string()]),
        };
        let mut request = self
            .inner
            .docs
            .request_from_chat_row(&reviewer_chat, &prompt)
            .ok_or_else(|| other("The reviewer's conversation is unavailable"))?;
        // Read-only whatever that conversation was changed to since.
        request.plan = true;
        request.auto_approve = false;
        request.sandbox = SandboxLevel::WorkspaceWrite;
        record.reviewer_chat_id = Some(reviewer_chat.clone());
        record.review_command = Some(crate::doc_host::computer_turn(
            id.clone(),
            SessionCommandPayload::Run {
                request,
                message_id: id.clone(),
            },
            format!("{TURN_ISSUER}{}", record.chat_id),
        ));
        record.hand_back = None;
        record.row = Some(Row {
            id: format!("review:{row}"),
            round: ReviewRound {
                round: record.at.round,
                max_rounds: record.settings.max_rounds,
                reviewer,
                reviewer_chat_id: reviewer_chat,
                state: ReviewState::Reviewing,
                findings: 0,
                notes: 0,
                detail: None,
            },
        });
        self.commit(record.clone())?;
        self.write_row(&record)?;
        self.send_review(&record).await
    }

    /// The reviewer's conversation, one per writer chat and kept across
    /// rounds so it remembers what it found.
    async fn prepare_reviewer(
        &self,
        record: &Record,
        writer: &Chat,
        reviewer: &Reviewer,
    ) -> Result<String, EngineError> {
        let workspace = &self.inner.workspace;
        let _exclusive = self.inner.sessions.archive_exclusive().await;
        let kept = match &record.reviewer_chat_id {
            Some(id) => workspace.chat(id)?.filter(|c| !c.archived),
            None => None,
        };
        let chat = match kept {
            Some(chat) => chat,
            None => {
                let thread = match &writer.thread_id {
                    Some(id) => self.chat(id)?,
                    None => writer.clone(),
                };
                let chat = workspace.create_thread_session(&thread, &crate::new_id())?;
                workspace.rename_chat(&chat.id, "Review")?;
                chat
            }
        };
        // A conversation of the thread may work in a checkout of its own.
        if chat.cwd != writer.cwd
            && let Some(cwd) = &writer.cwd
        {
            workspace.set_chat_cwd(&chat.id, cwd)?;
            if let Some(branch) = &writer.branch {
                workspace.set_chat_branch(&chat.id, branch)?;
            }
            if let Some(checkout) = &writer.checkout_id {
                workspace.set_chat_checkout(&chat.id, checkout)?;
            }
        }
        workspace.set_chat_config(
            &chat.id,
            &ChatConfig {
                harness: reviewer.harness,
                model: reviewer.model.clone(),
                reasoning: reviewer.reasoning,
                model_options: Default::default(),
                sandbox: SandboxLevel::WorkspaceWrite,
                plan: true,
            },
        )?;
        Ok(chat.id)
    }

    async fn send_review(&self, record: &Record) -> Result<(), EngineError> {
        let (Some(chat), Some(command), Some(row)) = (
            &record.reviewer_chat_id,
            &record.review_command,
            &record.row,
        ) else {
            return Ok(());
        };
        let SessionCommandPayload::Run {
            request,
            message_id,
        } = &command.payload
        else {
            return Ok(());
        };
        let shown = format!(
            "Review round {} of {}",
            row.round.round, row.round.max_rounds
        );
        self.write_message(chat, message_id, &request.prompt, shown)?;
        self.inner
            .docs
            .admit_computer_command(chat, command.clone())
            .await
    }

    /// Give the writer the findings as soon as the chat is idle. It goes the
    /// way CI repair does, so nothing the person sends or stops is overtaken.
    async fn send_hand_back(&self, record: &Record, back: &HandBack) -> Result<(), EngineError> {
        let chat = self.chat(&record.chat_id)?;
        let cwd = chat
            .cwd
            .as_deref()
            .and_then(|cwd| std::fs::canonicalize(cwd).ok())
            .ok_or_else(|| other("The chat has no checkout"))?;
        let branch = chat
            .source_context
            .as_ref()
            .map(|s| s.branch.as_str())
            .or(chat.branch.as_deref())
            .ok_or_else(|| other("The chat has no branch"))?;
        self.inner
            .docs
            .dispatch_ci_repair(
                &record.chat_id,
                &cwd,
                branch,
                &back.prompt,
                &back.id,
                || self.write_message(&chat.id, &back.id, &back.prompt, back.shown.clone()),
            )
            .await?;
        Ok(())
    }

    async fn stop_reviewer(&self, record: &Record) {
        let (Some(chat), Some(command)) = (&record.reviewer_chat_id, &record.review_command) else {
            return;
        };
        let id = message_id(command);
        // Only this review: the person may be using that conversation.
        let queued = self
            .inner
            .docs
            .cancel_automation_command(chat, &command.id, id)
            .await;
        let running = self.inner.sessions.stop_admitted_message(chat, id).await;
        for error in [queued.err(), running.err()].into_iter().flatten() {
            tracing::debug!(chat = %chat, %error, "review not stopped");
        }
    }

    /// A step that could not be carried out ends the loop with its reason.
    fn fail(&self, chat_id: &str, reason: &str) {
        let Some(mut record) = self.record(chat_id) else {
            return;
        };
        if !record.active() {
            return;
        }
        let mut row = record.row.take().unwrap_or_else(|| Row {
            id: format!("review:{}", record.seen_turn.as_deref().unwrap_or(chat_id)),
            round: ReviewRound {
                round: record.at.round,
                max_rounds: record.settings.max_rounds,
                reviewer: record
                    .settings
                    .reviewer
                    .clone()
                    .or_else(|| record.automatic.clone())
                    .unwrap_or_else(|| Reviewer {
                        harness: self.inner.docs.harness_for(chat_id),
                        model: None,
                        reasoning: None,
                    }),
                reviewer_chat_id: record.reviewer_chat_id.clone().unwrap_or_default(),
                state: ReviewState::Failed,
                findings: 0,
                notes: 0,
                detail: None,
            },
        });
        record.at.stage = Stage::Idle;
        row.round.state = ReviewState::Failed;
        row.round.detail = Some(first_line(reason));
        record.row = Some(row);
        let saved = self
            .commit(record.clone())
            .and_then(|()| self.write_row(&record));
        if let Err(error) = saved {
            tracing::warn!(chat = %chat_id, %error, "review loop failure not recorded");
        }
    }

    // --- Reading and writing the chats ---

    fn turn(&self, chat: &str, message: &str) -> Result<Turn, EngineError> {
        let entries = self.entries(chat)?;
        let Some(at) = entries.iter().position(|e| e.id == message) else {
            return Ok(Turn::Absent);
        };
        let rest = &entries[at + 1..];
        let next = rest.iter().position(|e| e.role == MessageRole::User);
        let answer: Vec<_> = rest[..next.unwrap_or(rest.len())]
            .iter()
            .filter(|e| e.role == MessageRole::Assistant)
            .collect();
        if next.is_none() && self.inner.sessions.turn_in_flight(chat) {
            return Ok(Turn::Running);
        }
        let Some(last) = answer.last() else {
            return Ok(Turn::Missing);
        };
        Ok(match (last.status, error_of(last)) {
            (Some(MessageStatus::Streaming), _) => Turn::Missing,
            (Some(MessageStatus::Aborted), Some(error)) if error.ends_with(RESUMING) => {
                Turn::Missing
            }
            (Some(MessageStatus::Aborted), None) => Turn::Stopped,
            (_, Some(error)) => Turn::Failed(first_line(error)),
            _ => Turn::Done(text_of(last)),
        })
    }

    /// Why the reviewer's turn never ran, if it was turned away.
    fn refused(&self, chat: &str, command: &str) -> Result<Option<String>, EngineError> {
        let commands = self.inner.docs.open(chat)?.doc().read_commands()?;
        Ok(commands
            .into_iter()
            .find(|c| c.id == command)
            .filter(|c| {
                !matches!(
                    c.status,
                    SessionCommandStatus::Pending | SessionCommandStatus::Applied
                )
            })
            .map(|c| c.resolution.unwrap_or_else(|| "it was turned away".into())))
    }

    /// Whether the awaited turn has been missing for too long.
    fn gone(&self, chat: &str) -> bool {
        self.missing()
            .entry(chat.to_owned())
            .or_insert_with(Instant::now)
            .elapsed()
            > MISSING_TURN
    }

    fn carried(&self, chat: &str) -> bool {
        lock(&self.inner.carried).contains_key(chat)
    }

    fn resumes_soon(&self, chat: &str) -> bool {
        lock(&self.inner.carried)
            .get(chat)
            .is_some_and(|since| since.elapsed() < RESUME_WINDOW)
    }

    /// Nothing the person sent is waiting to run.
    fn settled(&self, chat: &str) -> bool {
        let Ok(handle) = self.inner.docs.open(chat) else {
            return false;
        };
        handle.doc().read_queue().is_ok_and(|q| q.is_empty())
            && handle.doc().read_commands().is_ok_and(|commands| {
                !commands
                    .iter()
                    .any(|c| c.status == SessionCommandStatus::Pending)
            })
    }

    fn entries(&self, chat: &str) -> Result<Vec<SessionMessageEntry>, EngineError> {
        self.inner.docs.chat_entries(chat)
    }

    /// A message no person typed, written once under `id`; the run that
    /// follows uses it.
    fn write_message(
        &self,
        chat: &str,
        id: &str,
        prompt: &str,
        shown: String,
    ) -> Result<(), EngineError> {
        if self.entries(chat)?.iter().any(|e| e.id == id) {
            return Ok(());
        }
        self.push(
            chat,
            id,
            MessageRole::User,
            vec![
                MessagePart::Text {
                    id: "t0".into(),
                    text: prompt.into(),
                },
                MessagePart::MessageSource {
                    id: "source".into(),
                    source: MessageSource::Review { text: shown },
                },
            ],
        )
    }

    /// Write the round's row, or bring it up to date.
    fn write_row(&self, record: &Record) -> Result<(), EngineError> {
        let Some(row) = &record.row else {
            return Ok(());
        };
        let handle = self.inner.docs.open(&record.chat_id)?;
        if handle.doc().update_review(&row.id, &row.round)? {
            return Ok(());
        }
        self.push(
            &record.chat_id,
            &row.id,
            MessageRole::System,
            vec![MessagePart::Review {
                id: "review".into(),
                review: row.round.clone(),
            }],
        )
    }

    fn push(
        &self,
        chat: &str,
        id: &str,
        role: MessageRole,
        parts: Vec<MessagePart>,
    ) -> Result<(), EngineError> {
        self.inner
            .docs
            .open(chat)?
            .doc()
            .push_message(&SessionMessageEntry {
                id: id.into(),
                role,
                parts,
                created_at: crate::now_ms(),
                device_id: self.inner.docs.device_id().into(),
                status: Some(MessageStatus::Complete),
                continuation_of: None,
                duration_ms: None,
            })?;
        Ok(())
    }

    fn explain(&self, chat_id: &str, reason: &str) -> Result<(), EngineError> {
        let Some(mut record) = self.record(chat_id) else {
            return Ok(());
        };
        if let Some(row) = &mut record.row {
            row.round.detail = Some(first_line(reason));
        }
        self.commit(record)
    }

    // --- Records ---

    fn chat(&self, id: &str) -> Result<Chat, EngineError> {
        self.inner
            .workspace
            .chat(id)?
            .ok_or_else(|| other("Chat no longer exists"))
    }

    fn status(&self, chat_id: &str) -> Result<ReviewLoopStatus, EngineError> {
        self.record(chat_id)
            .map(|r| r.status())
            .ok_or_else(|| other("This chat has no review loop"))
    }

    fn record(&self, chat_id: &str) -> Option<Record> {
        self.store().records.get(chat_id).cloned()
    }

    fn commit(&self, record: Record) -> Result<(), EngineError> {
        let mut store = self.store();
        if store.records.get(&record.chat_id) == Some(&record) {
            return Ok(());
        }
        store.save(record)?;
        self.inner.updates.send_replace(statuses(&store));
        self.inner.wake.notify_one();
        Ok(())
    }

    fn store(&self) -> MutexGuard<'_, Store> {
        lock(&self.inner.store)
    }

    fn missing(&self) -> MutexGuard<'_, HashMap<String, Instant>> {
        lock(&self.inner.missing)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn statuses(store: &Store) -> Vec<ReviewLoopStatus> {
    let mut statuses: Vec<_> = store.records.values().map(Record::status).collect();
    statuses.sort_by(|a, b| a.chat_id.cmp(&b.chat_id));
    statuses
}

fn check_reviewer(settings: &ReviewLoopSettings) -> Result<(), EngineError> {
    match &settings.reviewer {
        Some(reviewer) if !can_review(reviewer.harness) => {
            Err(other("This agent can't review: it has no read-only mode."))
        }
        _ => Ok(()),
    }
}

fn message_id(command: &zuse_doc::SessionCommandEntry) -> &str {
    match &command.payload {
        SessionCommandPayload::Run { message_id, .. } => message_id,
        _ => &command.id,
    }
}

/// The last entry a turn or a person wrote; the loop's own rows don't count.
fn newest(entries: &[SessionMessageEntry]) -> Option<&str> {
    entries
        .iter()
        .rfind(|e| e.role != MessageRole::System)
        .map(|e| e.id.as_str())
}

fn last_reply(entries: &[SessionMessageEntry]) -> Option<&SessionMessageEntry> {
    entries.iter().rfind(|e| e.role == MessageRole::Assistant)
}

/// Whether the chat's last turn is the loop's own hand-back, with nothing the
/// person added.
fn answers(entries: &[SessionMessageEntry], record: &Record) -> bool {
    let last = entries.iter().rfind(|e| e.role == MessageRole::User);
    matches!((last, &record.hand_back), (Some(e), Some(back)) if e.id == back.id)
}

fn last_request(entries: &[SessionMessageEntry]) -> String {
    entries
        .iter()
        .rfind(|e| e.role == MessageRole::User)
        .map(text_of)
        .unwrap_or_default()
}

fn text_of(entry: &SessionMessageEntry) -> String {
    let texts: Vec<_> = entry
        .parts
        .iter()
        .filter_map(|part| match part {
            MessagePart::Text { text, .. } if !text.trim().is_empty() => Some(text.as_str()),
            _ => None,
        })
        .collect();
    texts.join("\n\n")
}

fn error_of(entry: &SessionMessageEntry) -> Option<&str> {
    entry.parts.iter().rev().find_map(|part| match part {
        MessagePart::Error { message, .. } => Some(message.as_str()),
        _ => None,
    })
}

fn first_line(text: &str) -> String {
    let line = text.trim().lines().next().unwrap_or_default();
    prompt::cut(line, 200).trim_end_matches('.').to_owned()
}

fn count(items: &[String]) -> u32 {
    u32::try_from(items.len()).unwrap_or(u32::MAX)
}

fn other(error: impl std::fmt::Display) -> EngineError {
    EngineError::Other(error.to_string())
}
