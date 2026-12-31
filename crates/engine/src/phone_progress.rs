//! Reports what this computer's chats are doing to the phones that follow it
//! (see [`zuse_protocol::phone_progress`]).
//!
//! A phone asks for it while it is connected, and gives the key its words are
//! sealed with. Without such a phone, or signed out, nothing is reported. A
//! chat that starts, waits or ends is reported at once, and how far a run has
//! come now and then. While a chat runs the report repeats, so the server can
//! tell a computer that went to sleep from one that is working.
//!
//! A chat the lead has a card for needs the person, like one that asked a
//! question, whatever its agent's last turn came to.

use crate::cloud::identity::CloudIdentity;
use crate::{
    SessionsEngine, WorkspaceHost,
    interns::{Interns, LeadOnPhones},
};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;
use tokio::sync::Notify;
use zuse_protocol::Session;
use zuse_protocol::phone_progress::{
    FollowPhone, HEARTBEAT_MS, MAX_CHATS, NamedRun, ProgressState, RUN_EVERY_MS, Report, Reported,
    ReportedChat, Texts, order, seal::Key, valid_id,
};

/// Changes that come together go out as one report.
const SETTLE: Duration = Duration::from_millis(300);
/// The pause after a report that could not be sent.
const RETRY: Duration = Duration::from_secs(15);
/// Phones one computer keeps, the latest to ask first.
const MAX_PHONES: usize = 8;

#[derive(Clone)]
pub struct PhoneProgress {
    inner: Arc<Inner>,
}

struct Inner {
    /// Shared by every workspace profile of this computer.
    path: PathBuf,
    computer: String,
    workspace: WorkspaceHost,
    sessions: SessionsEngine,
    interns: Interns,
    wake: Arc<Notify>,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Follower {
    phone: String,
    key: String,
}

impl PhoneProgress {
    pub fn new(
        data_dir: &std::path::Path,
        computer: String,
        workspace: WorkspaceHost,
        sessions: SessionsEngine,
        interns: Interns,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                path: data_dir.join("phone-progress.json"),
                computer,
                workspace,
                sessions,
                interns,
                wake: Arc::default(),
                task: Mutex::new(None),
            }),
        }
    }

    /// Starts reporting as `auth`, instead of whoever it was before.
    pub fn attach(&self, auth: CloudIdentity) {
        self.attach_to(auth.clone(), auth);
    }

    fn attach_to(&self, auth: CloudIdentity, server: impl Server) {
        let task = tokio::spawn(run(Arc::downgrade(&self.inner), auth, server));
        let mut slot = self
            .inner
            .task
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(old) = slot.replace(task) {
            old.abort();
        }
    }

    /// A phone starts or stops following this computer.
    pub fn follow(&self, request: FollowPhone) -> Result<()> {
        anyhow::ensure!(valid_id(&request.phone), "Invalid phone.");
        let mut followers = self.inner.followers();
        followers.retain(|follower| follower.phone != request.phone);
        if let Some(key) = request.key {
            Key::parse(&key).context("Invalid phone key.")?;
            followers.insert(
                0,
                Follower {
                    phone: request.phone,
                    key,
                },
            );
            followers.truncate(MAX_PHONES);
        }
        self.inner.keep(&followers)?;
        self.inner.wake.notify_one();
        Ok(())
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        let slot = self.task.get_mut().unwrap_or_else(PoisonError::into_inner);
        if let Some(task) = slot.take() {
            task.abort();
        }
    }
}

impl Inner {
    fn followers(&self) -> Vec<Follower> {
        std::fs::read(&self.path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn keep(&self, followers: &[Follower]) -> Result<()> {
        crate::auth::write_private(&self.path, &serde_json::to_vec(followers)?)
            .context("This computer could not save the phone.")
    }

    /// Drops the phones that were told of this report's chats and are no longer
    /// on the account.
    fn forget_unknown(&self, told: &[Follower], answer: &Reported) {
        let gone = |f: &Follower| {
            told.iter().any(|told| told.phone == f.phone) && !answer.phones.contains(&f.phone)
        };
        let mut followers = self.followers();
        let before = followers.len();
        followers.retain(|follower| !gone(follower));
        if followers.len() < before
            && let Err(error) = self.keep(&followers)
        {
            tracing::warn!(%error, "a phone that left could not be forgotten");
        }
    }

    /// The chats a person sees in their chat list that have something to show.
    fn progress(&self, sessions: &[Session], now: DateTime<Utc>) -> Vec<Progress> {
        let runs = self.sessions.watch_runs();
        let lead = self
            .interns
            .lead_on_phones(now.timestamp_millis())
            .unwrap_or_else(|error| {
                tracing::warn!(%error, "phones are not told of the lead's cards");
                Default::default()
            });
        let mut progress: Vec<Progress> = sessions
            .iter()
            .filter_map(|session| {
                let (state, since) = shown_state(session, &lead, now)?;
                let chat = self.workspace.chat(&session.chat_id).ok().flatten()?;
                (chat.is_top_level() && !chat.archived).then(|| Progress {
                    id: chat.id,
                    state,
                    since: since.timestamp_millis(),
                    title: chat.title,
                    run: runs.borrow().get(&session.chat_id).cloned(),
                })
            })
            .collect();
        progress
            .sort_by(|a, b| order(a.state, a.since, &a.id).cmp(&order(b.state, b.since, &b.id)));
        progress.truncate(MAX_CHATS);
        progress
    }

    fn report(&self, progress: &[Progress], followers: &[Follower]) -> Report {
        let keys: Vec<(&str, Key)> = followers
            .iter()
            .filter_map(|follower| Some((follower.phone.as_str(), Key::parse(&follower.key)?)))
            .collect();
        let chats = progress.iter().enumerate().map(|(place, chat)| {
            // A phone lists the steps of its first chat only.
            let steps = chat.run.as_ref().filter(|_| place == 0);
            let steps = steps.map_or(&[][..], |run| &run.step_names);
            let texts = Texts::of(chat.title.as_deref(), steps);
            let sealed: BTreeMap<String, Texts> = keys
                .iter()
                .map(|(phone, key)| ((*phone).to_owned(), texts.seal(key, &chat.id)))
                .collect();
            ReportedChat {
                id: chat.id.clone(),
                state: chat.state,
                since: chat.since,
                run: chat.run.as_ref().map(|run| run.run.clone()),
                texts: sealed,
            }
        });
        Report {
            computer: self.computer.clone(),
            chats: chats.collect(),
        }
    }
}

/// The state a phone shows `session` in, and since when.
fn shown_state(
    session: &Session,
    lead: &LeadOnPhones,
    now: DateTime<Utc>,
) -> Option<(ProgressState, DateTime<Utc>)> {
    match ProgressState::of(session, now) {
        // The lead reads along all day, which is nothing to show.
        Some((ProgressState::Working, _))
            if lead.coordinator.as_deref() == Some(&*session.chat_id) =>
        {
            None
        }
        Some((state, since)) if state.live() => Some((state, since)),
        ended => {
            let card = lead.cards.get(&session.chat_id);
            card.and_then(|at| DateTime::from_timestamp_millis(*at))
                .map(|at| (ProgressState::Waiting, at))
                .or(ended)
        }
    }
}

/// What a report says before its words are sealed: sealing never gives the
/// same text twice, so this is what tells whether something changed.
#[derive(Clone, PartialEq)]
struct Progress {
    id: String,
    state: ProgressState,
    since: i64,
    title: Option<String>,
    run: Option<NamedRun>,
}

/// Whether both name the same chats in the same states, however far the runs
/// have come.
fn same_chats(a: &[Progress], b: &[Progress]) -> bool {
    let says = |chat: &Progress| (chat.id.clone(), chat.state, chat.since, chat.title.clone());
    a.iter().map(says).eq(b.iter().map(says))
}

/// The account's server.
#[async_trait::async_trait]
trait Server: Send + Sync + 'static {
    async fn report(&self, report: &Report) -> Result<Reported>;
}

#[async_trait::async_trait]
impl Server for CloudIdentity {
    async fn report(&self, report: &Report) -> Result<Reported> {
        let answer = crate::cloud::account_request(
            self,
            reqwest::Method::POST,
            &["v1", "cloud", "phone-progress", "report"],
            Some(serde_json::to_value(report)?),
            "Sign in to Zuse to show progress on your phone.",
        )
        .await?;
        Ok(serde_json::from_value(answer)?)
    }
}

async fn run(inner: Weak<Inner>, auth: CloudIdentity, server: impl Server) {
    let Some((mut statuses, mut runs, mut interns, wake)) = inner.upgrade().map(|inner| {
        (
            inner.sessions.watch_sessions(),
            inner.sessions.watch_runs(),
            inner.interns.watch(),
            inner.wake.clone(),
        )
    }) else {
        return;
    };
    let mut account = auth.watch_state();
    // What the last report said, sent or not.
    let mut last: Vec<Progress> = Vec::new();
    loop {
        let sessions = statuses.borrow_and_update().clone();
        runs.mark_unchanged();
        interns.mark_unchanged();
        let Some(strong) = inner.upgrade() else {
            return;
        };
        let followers = strong.followers();
        let progress = strong.progress(&sessions, Utc::now());
        let nothing_new = progress.is_empty() && last.is_empty();
        let mut wait = None;
        if !followers.is_empty() && auth.user_id().is_some() && !nothing_new {
            match server.report(&strong.report(&progress, &followers)).await {
                Ok(answer) => {
                    strong.forget_unknown(&followers, &answer);
                    if progress.iter().any(|chat| chat.state.live()) {
                        wait = Some(Duration::from_millis(HEARTBEAT_MS as u64));
                    }
                }
                Err(error) => {
                    tracing::debug!(%error, "phone progress not reported");
                    wait = Some(RETRY);
                }
            }
            last = progress;
        }
        drop(strong);
        let again = async {
            match wait {
                Some(wait) => tokio::time::sleep(wait).await,
                None => std::future::pending().await,
            }
        };
        // Sessions are touched every few seconds while they run. Only a
        // change of what a phone shows ends the wait early, and a run that
        // came further not before its time.
        let run_due = tokio::time::Instant::now() + Duration::from_millis(RUN_EVERY_MS as u64);
        let changed = async {
            let mut further = false;
            loop {
                tokio::select! {
                    changed = statuses.changed() => changed.ok()?,
                    changed = runs.changed() => changed.ok()?,
                    changed = interns.changed() => changed.ok()?,
                    () = tokio::time::sleep_until(run_due), if further => return Some(()),
                }
                let sessions = statuses.borrow_and_update().clone();
                let progress = inner.upgrade()?.progress(&sessions, Utc::now());
                if !same_chats(&progress, &last) {
                    tokio::time::sleep(SETTLE).await;
                    return Some(());
                }
                further = progress != last;
            }
        };
        tokio::select! {
            () = again => {}
            () = wake.notified() => {}
            Ok(()) = account.changed() => {}
            Some(()) = changed => {}
            else => return,
        }
    }
}

#[cfg(test)]
mod tests;
