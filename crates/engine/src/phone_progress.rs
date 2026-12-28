//! Reports what this computer's chats are doing to the phones that follow it
//! (see [`zuse_protocol::phone_progress`]).
//!
//! A phone asks for it while it is connected, and gives the key its titles are
//! sealed with. Without such a phone, or signed out, nothing is reported. A
//! change goes out at once; while a chat runs the report repeats, so the
//! server can tell a computer that went to sleep from one that is working.

use crate::cloud::identity::CloudIdentity;
use crate::{SessionsEngine, WorkspaceHost};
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
    FollowPhone, HEARTBEAT_MS, MAX_CHATS, ProgressState, Report, Reported, ReportedChat, seal::Key,
    valid_id,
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
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                path: data_dir.join("phone-progress.json"),
                computer,
                workspace,
                sessions,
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
        let mut progress: Vec<Progress> = sessions
            .iter()
            .filter_map(|session| {
                let (state, since) = ProgressState::of(session, now)?;
                let chat = self.workspace.chat(&session.chat_id).ok().flatten()?;
                (chat.is_top_level() && !chat.archived).then(|| Progress {
                    id: chat.id,
                    state,
                    since: since.timestamp_millis(),
                    title: chat.title,
                })
            })
            .collect();
        progress.sort_by_key(|chat| (!chat.state.live(), std::cmp::Reverse(chat.since)));
        progress.truncate(MAX_CHATS);
        progress
    }

    fn report(&self, progress: &[Progress], followers: &[Follower]) -> Report {
        let keys: Vec<(&str, Key)> = followers
            .iter()
            .filter_map(|follower| Some((follower.phone.as_str(), Key::parse(&follower.key)?)))
            .collect();
        let chats = progress.iter().map(|chat| {
            let title = chat.title.as_deref().unwrap_or_default();
            let titles: BTreeMap<String, String> = keys
                .iter()
                .filter(|_| !title.is_empty())
                .filter_map(|(phone, key)| Some(((*phone).to_owned(), key.seal(&chat.id, title)?)))
                .collect();
            ReportedChat {
                id: chat.id.clone(),
                state: chat.state,
                since: chat.since,
                titles,
            }
        });
        Report {
            computer: self.computer.clone(),
            chats: chats.collect(),
        }
    }
}

/// What a report says before its titles are sealed: sealing never gives the
/// same text twice, so this is what tells whether something changed.
#[derive(Clone, PartialEq)]
struct Progress {
    id: String,
    state: ProgressState,
    since: i64,
    title: Option<String>,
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
    let Some((mut statuses, wake)) = inner
        .upgrade()
        .map(|inner| (inner.sessions.watch_sessions(), inner.wake.clone()))
    else {
        return;
    };
    let mut account = auth.watch_state();
    // What the last report said, sent or not.
    let mut last: Vec<Progress> = Vec::new();
    loop {
        let sessions = statuses.borrow_and_update().clone();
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
        // change of what a phone shows ends the wait early.
        let changed = async {
            loop {
                statuses.changed().await.ok()?;
                let sessions = statuses.borrow_and_update().clone();
                if inner.upgrade()?.progress(&sessions, Utc::now()) != last {
                    tokio::time::sleep(SETTLE).await;
                    return Some(());
                }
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
