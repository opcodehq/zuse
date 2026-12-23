//! Run groups (`zuse_protocol::run_groups`): one prompt sent to several
//! models, each in its own chat and worktree cut from one commit.
//!
//! The group is saved before its chats exist, and every chat, message and
//! command id is known by then, so a restart in the middle of a launch
//! repeats it without a second chat or turn. From there the candidates are
//! ordinary chats: worktrees, account limits, queues and restart recovery work
//! as for any other. This service only follows them and keeps what the
//! comparison shows, so it survives a restart and an archived worktree.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio::sync::{Notify, watch};
use zuse_doc::{SessionCommandEntry, SessionCommandPayload, SessionCommandStatus};
use zuse_model::{MessagePart, MessageRole, MessageStatus, SessionMessageEntry};
use zuse_protocol::run_groups::{
    MAX_CANDIDATES, MIN_CANDIDATES, RunGroup, RunGroupChanges, RunGroupMember, RunGroupState,
    RunGroupStatus, StartRunGroup,
};
use zuse_protocol::{RunRequest, SandboxLevel, Session, SessionStatus, WorktreeSpec};

use crate::usage::Usage;
use crate::{DocHost, EngineError, Repos, SessionsEngine, WorkspaceHost};

/// How often a candidate whose session says nothing is looked at again: its
/// worktree is being created, or creating it failed.
const POLL: Duration = Duration::from_secs(1);
/// Longer than a usage scan is shared (`Usage::attributed`).
const USAGE_SETTLES: Duration = Duration::from_secs(6);
/// Chosen groups kept on disk.
const RESOLVED_LIMIT: usize = 100;
const MESSAGE_LIMIT: usize = 4_000;

#[derive(Clone)]
pub struct RunGroups {
    inner: Arc<Inner>,
}

struct Inner {
    path: PathBuf,
    state: Mutex<Vec<Stored>>,
    /// What the session said when a candidate's result was last read.
    read: Mutex<HashMap<String, SessionMark>>,
    /// One choice at a time.
    choosing: tokio::sync::Mutex<()>,
    workspace: WorkspaceHost,
    docs: DocHost,
    sessions: SessionsEngine,
    repos: Repos,
    usage: Usage,
    updates: watch::Sender<Vec<RunGroup>>,
    wake: Arc<Notify>,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    group: RunGroup,
    /// The request, until every candidate has its message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    launch: Option<StartRunGroup>,
    /// A choice was made and its archiving has not finished.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    choosing: bool,
    /// The chats the choice archived, which reopening the group restores.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    archived: Vec<String>,
}

impl Stored {
    /// What clients see. After a choice they only need to know which chats
    /// belonged together, not the prompt and answers.
    fn published(&self) -> RunGroup {
        let mut group = self.group.clone();
        if !group.is_open() && !self.choosing {
            group.prompt.clear();
        }
        group
    }
}

type SessionMark = (
    Option<SessionStatus>,
    Option<String>,
    Option<chrono::DateTime<Utc>>,
);

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn other(message: &str) -> EngineError {
    EngineError::Other(message.into())
}

impl RunGroups {
    pub fn new(
        store_root: &Path,
        workspace: WorkspaceHost,
        docs: DocHost,
        sessions: SessionsEngine,
        repos: Repos,
        usage: Usage,
    ) -> Self {
        let path = store_root.join("run-groups.json");
        let state: Vec<Stored> = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                tracing::warn!(%error, "saved run groups could not be read");
                Vec::new()
            }),
            Err(_) => Vec::new(),
        };
        let (updates, _) = watch::channel(state.iter().map(Stored::published).collect());
        Self {
            inner: Arc::new(Inner {
                path,
                state: Mutex::new(state),
                read: Mutex::default(),
                choosing: tokio::sync::Mutex::new(()),
                workspace,
                docs,
                sessions,
                repos,
                usage,
                updates,
                wake: Arc::new(Notify::new()),
                task: Mutex::new(None),
            }),
        }
    }

    /// Finish launches a restart cut short, then follow the open groups.
    pub fn start(&self) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        self.drop_chatless();
        let task = runtime.spawn(follow(
            Arc::downgrade(&self.inner),
            self.inner.wake.clone(),
            self.inner.sessions.watch_sessions(),
        ));
        if let Some(old) = lock(&self.inner.task).replace(task) {
            old.abort();
        }
    }

    /// Forget open groups whose chats are all gone.
    fn drop_chatless(&self) {
        let Ok(chats) = self.inner.workspace.read_chats() else {
            return;
        };
        let gone = |s: &Stored| {
            let known = |m: &RunGroupMember| chats.iter().any(|chat| chat.id == m.chat_id);
            s.group.is_open() && s.launch.is_none() && !s.group.members.iter().any(known)
        };
        if lock(&self.inner.state).iter().any(gone)
            && let Err(error) = self.inner.change(|state| state.retain(|s| !gone(s)))
        {
            tracing::warn!(%error, "run groups without chats not removed");
        }
    }

    pub fn shutdown(&self) {
        if let Some(task) = lock(&self.inner.task).take() {
            task.abort();
        }
    }

    pub fn subscribe(&self) -> watch::Receiver<Vec<RunGroup>> {
        self.inner.updates.subscribe()
    }

    pub fn group(&self, id: &str) -> Option<RunGroup> {
        lock(&self.inner.state)
            .iter()
            .find(|s| s.group.id == id)
            .map(|s| s.group.clone())
    }

    /// The open group whose thread row is `chat_id`.
    pub(crate) fn led_by(&self, chat_id: &str) -> Option<RunGroup> {
        lock(&self.inner.state)
            .iter()
            .find(|s| s.group.is_open() && s.group.lead == chat_id)
            .map(|s| s.group.clone())
    }

    pub(crate) async fn choosing(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.inner.choosing.lock().await
    }

    /// Choices a restart cut short.
    pub(crate) fn unfinished_choices(&self) -> Vec<String> {
        lock(&self.inner.state)
            .iter()
            .filter(|s| s.choosing)
            .map(|s| s.group.id.clone())
            .collect()
    }

    /// Save the group, then create a chat per pick and queue its message.
    pub async fn launch(&self, request: StartRunGroup) -> Result<RunGroup, EngineError> {
        if let Some(group) = self.group(&request.group_id) {
            return Ok(group);
        }
        validate(&request)?;
        let space = self
            .inner
            .workspace
            .space(&request.space_id)?
            .filter(|space| space.device_id == self.inner.docs.device_id())
            .ok_or_else(|| other("Choose a project on this computer."))?;
        let base = self
            .inner
            .repos
            .worktree_base_commit(Path::new(&space.path), request.base.as_deref())
            .await?;
        let group = RunGroup {
            id: request.group_id.clone(),
            space_id: space.id,
            prompt: request.prompt.chars().take(MESSAGE_LIMIT).collect(),
            base,
            state: RunGroupState::Open,
            winner: None,
            lead: request.picks[0].chat_id.clone(),
            members: request
                .picks
                .iter()
                .map(|pick| RunGroupMember {
                    chat_id: pick.chat_id.clone(),
                    config: pick.config.clone(),
                    status: RunGroupStatus::Running,
                    error: None,
                    message: None,
                    duration_ms: None,
                    cost_usd: None,
                    changes: None,
                })
                .collect(),
            created_at: Utc::now(),
        };
        let id = group.id.clone();
        let existing = self.inner.change(|state| {
            if let Some(stored) = state.iter().find(|s| s.group.id == id) {
                return Some(stored.group.clone());
            }
            state.push(Stored {
                group,
                launch: Some(request),
                choosing: false,
                archived: Vec::new(),
            });
            None
        })?;
        if let Some(existing) = existing {
            return Ok(existing);
        }
        if let Err(error) = self.inner.launch_saved(&id) {
            // Nothing to compare without the chat that stands for the group.
            self.inner
                .change(|state| state.retain(|s| s.group.id != id))?;
            return Err(error);
        }
        self.inner.wake.notify_one();
        self.group(&id).ok_or_else(|| other("The run was removed."))
    }

    /// Record the choice. Returns the group and the chats to archive.
    pub(crate) fn choose(
        &self,
        id: &str,
        winner: Option<&str>,
    ) -> Result<(RunGroup, Vec<String>), EngineError> {
        let group = self
            .group(id)
            .ok_or_else(|| other("This run no longer exists."))?;
        if group.is_open() {
            if let Some(winner) = winner {
                if group.member(winner).is_none() {
                    return Err(other("This chat is not part of the run."));
                }
                let chat = self.inner.workspace.chat(winner)?;
                if chat.is_none_or(|chat| chat.archived) {
                    return Err(other("Restore this chat before keeping it."));
                }
            }
        } else if group.winner.as_deref() != winner {
            return Err(other("A choice was already made for this run."));
        }
        let group = self
            .inner
            .change(|state| {
                let stored = state.iter_mut().find(|s| s.group.id == id)?;
                if stored.group.is_open() {
                    stored.group.state = match winner {
                        Some(_) => RunGroupState::Kept,
                        None => RunGroupState::Closed,
                    };
                    stored.group.winner = winner.map(str::to_owned);
                    stored.choosing = true;
                    stored.launch = None;
                }
                Some(stored.clone())
            })?
            .ok_or_else(|| other("This run no longer exists."))?;
        if !group.choosing {
            return Ok((group.group, Vec::new()));
        }
        let group = group.group;
        let mut losers = Vec::new();
        for member in &group.members {
            if group.winner.as_deref() != Some(member.chat_id.as_str())
                && self.inner.live(&member.chat_id)?
            {
                losers.push(member.chat_id.clone());
            }
        }
        self.inner.change(|state| {
            if let Some(stored) = state.iter_mut().find(|s| s.group.id == id) {
                for chat_id in &losers {
                    if !stored.archived.contains(chat_id) {
                        stored.archived.push(chat_id.clone());
                    }
                }
            }
        })?;
        Ok((group, losers))
    }

    /// The chats to restore before a chosen group can be compared again.
    pub(crate) fn archived_by_choice(&self, id: &str) -> Result<Vec<String>, EngineError> {
        let archived = lock(&self.inner.state)
            .iter()
            .find(|s| s.group.id == id)
            .map(|s| s.archived.clone())
            .ok_or_else(|| other("This run no longer exists."))?;
        let mut restore = Vec::new();
        for chat_id in archived {
            if self
                .inner
                .workspace
                .chat(&chat_id)?
                .is_some_and(|chat| chat.archived)
            {
                restore.push(chat_id);
            }
        }
        Ok(restore)
    }

    /// Take the choice back: the candidates can be compared again.
    pub(crate) fn reopen(&self, id: &str) -> Result<RunGroup, EngineError> {
        let group = self
            .group(id)
            .ok_or_else(|| other("This run no longer exists."))?;
        if group.is_open() {
            return Ok(group);
        }
        let lead = self.inner.live_lead(
            group.members.iter().map(|m| m.chat_id.as_str()),
            &group.lead,
        )?;
        for member in &group.members {
            lock(&self.inner.read).remove(&member.chat_id);
        }
        self.inner.change(|state| {
            if let Some(stored) = state.iter_mut().find(|s| s.group.id == id) {
                stored.group.state = RunGroupState::Open;
                stored.group.winner = None;
                stored.group.lead = lead;
                // The choice stopped the ones it archived.
                for member in &mut stored.group.members {
                    if stored.archived.contains(&member.chat_id) && !member.status.is_settled() {
                        member.status = RunGroupStatus::Stopped;
                    }
                }
                stored.archived.clear();
            }
        })?;
        self.inner.wake.notify_one();
        self.group(id)
            .ok_or_else(|| other("This run no longer exists."))
    }

    /// The project was removed with all of its chats.
    pub(crate) fn forget_space(&self, space_id: &str) -> Result<(), EngineError> {
        self.inner
            .change(|state| state.retain(|s| s.group.space_id != space_id))
    }

    pub(crate) fn chosen(&self, id: &str) -> Result<(), EngineError> {
        self.inner.change(|state| {
            if let Some(stored) = state.iter_mut().find(|s| s.group.id == id) {
                stored.choosing = false;
                for member in &mut stored.group.members {
                    member.message = None;
                }
            }
            let mut extra = state
                .iter()
                .filter(|s| !s.group.is_open())
                .count()
                .saturating_sub(RESOLVED_LIMIT);
            state.retain(|s| {
                let drop = extra > 0 && !s.group.is_open() && !s.choosing;
                extra -= usize::from(drop);
                !drop
            });
        })
    }

    /// `chat_id` is being deleted: the group goes on with the others. One
    /// candidate left is just a thread.
    pub(crate) fn forget(&self, chat_id: &str) -> Result<(), EngineError> {
        let Some(group) =
            zuse_protocol::run_groups::open_group(&self.inner.updates.borrow(), chat_id).cloned()
        else {
            return Ok(());
        };
        let rest: Vec<String> = group
            .members
            .iter()
            .map(|m| m.chat_id.clone())
            .filter(|id| id != chat_id)
            .collect();
        let lead = match rest.first() {
            None => None,
            Some(first) if group.lead == chat_id => Some(
                self.inner
                    .live_lead(rest.iter().map(String::as_str), first)?,
            ),
            Some(_) => Some(group.lead.clone()),
        };
        self.inner.change(|state| {
            state.retain_mut(|stored| {
                if stored.group.id != group.id {
                    return true;
                }
                let Some(lead) = lead.clone() else {
                    return false;
                };
                stored.group.lead = lead.clone();
                stored.group.members.retain(|m| m.chat_id != chat_id);
                if stored.group.members.len() == 1 {
                    stored.group.state = RunGroupState::Kept;
                    stored.group.winner = Some(lead);
                }
                true
            });
        })
    }
}

fn validate(request: &StartRunGroup) -> Result<(), EngineError> {
    if !(MIN_CANDIDATES..=MAX_CANDIDATES).contains(&request.picks.len()) {
        return Err(EngineError::Other(format!(
            "Choose {MIN_CANDIDATES} to {MAX_CANDIDATES} models."
        )));
    }
    let mut ids = HashSet::new();
    let valid = |id: &str| !id.is_empty() && id.len() <= 200;
    if !valid(&request.group_id)
        || request
            .picks
            .iter()
            .any(|pick| !valid(&pick.chat_id) || !ids.insert(pick.chat_id.as_str()))
    {
        return Err(other("Every model needs its own chat."));
    }
    if request.prompt.trim().is_empty() {
        return Err(other("Write a message first."));
    }
    Ok(())
}

impl Inner {
    /// Change the saved groups, write them, and tell the watchers.
    fn change<R>(&self, edit: impl FnOnce(&mut Vec<Stored>) -> R) -> Result<R, EngineError> {
        let mut state = lock(&self.state);
        let mut next = state.clone();
        let result = edit(&mut next);
        crate::archives::durable_json(&self.path, &next)?;
        *state = next;
        let groups: Vec<_> = state.iter().map(Stored::published).collect();
        self.updates.send_if_modified(|current| {
            let changed = *current != groups;
            *current = groups;
            changed
        });
        Ok(result)
    }

    /// Whether a chat exists and is not archived.
    fn live(&self, chat_id: &str) -> Result<bool, EngineError> {
        Ok(self
            .workspace
            .chat(chat_id)?
            .is_some_and(|chat| !chat.archived))
    }

    /// The candidate to stand for the group: `current` while it is live, else
    /// the first live one, so the group keeps its thread row.
    fn live_lead<'a>(
        &self,
        members: impl Iterator<Item = &'a str>,
        current: &str,
    ) -> Result<String, EngineError> {
        if !self.live(current)? {
            for id in members {
                if self.live(id)? {
                    return Ok(id.to_owned());
                }
            }
        }
        Ok(current.to_owned())
    }

    fn change_member(&self, chat_id: &str, edit: impl FnOnce(&mut RunGroupMember)) {
        let changed = self.change(|state| {
            if let Some(member) = state
                .iter_mut()
                .filter(|s| s.group.is_open())
                .flat_map(|s| &mut s.group.members)
                .find(|m| m.chat_id == chat_id)
            {
                edit(member);
            }
        });
        if let Err(error) = changed {
            tracing::warn!(chat = %chat_id, %error, "run group result not saved");
        }
    }

    /// Create the chats and queue the message of a saved group. Repeats
    /// safely. A candidate that cannot start fails alone; the first one stands
    /// for the group, so its chat has to exist.
    fn launch_saved(&self, id: &str) -> Result<(), EngineError> {
        let Some((group, request)) = lock(&self.state)
            .iter()
            .find(|s| s.group.id == id && s.group.is_open())
            .and_then(|s| Some((s.group.clone(), s.launch.clone()?)))
        else {
            return Ok(());
        };
        let space = self
            .workspace
            .space(&group.space_id)?
            .ok_or_else(|| other("The project no longer exists."))?;
        for pick in &request.picks {
            // Each is a thread of its own, so every agent works under the same
            // rules; clients list the group as one row.
            let created = self.workspace.create_chat_with_parent(
                &pick.chat_id,
                Some(&space.id),
                None,
                Some(pick.config.clone()),
                None,
                None,
            );
            if pick.chat_id == group.lead {
                created?;
            } else if let Err(error) = created {
                self.fail(&pick.chat_id, error.to_string());
                continue;
            }
            let config = &pick.config;
            let mut model_options = config.model_options.clone();
            model_options.extend(request.run_options.clone());
            let command = SessionCommandPayload::Run {
                request: run_request(&group, &request, &space.path, config, model_options),
                message_id: format!("{}-prompt", pick.chat_id),
            };
            if let Err(error) = self.docs.queue_identified_command(
                &pick.chat_id,
                command,
                Vec::new(),
                format!("{}-start", pick.chat_id),
            ) {
                self.fail(&pick.chat_id, error.to_string());
            }
        }
        self.change(|state| {
            if let Some(stored) = state.iter_mut().find(|s| s.group.id == id) {
                stored.launch = None;
            }
        })
    }

    fn fail(&self, chat_id: &str, error: String) {
        self.change_member(chat_id, |member| {
            member.status = RunGroupStatus::Failed;
            member.error = Some(error);
        });
    }

    /// Bring one candidate up to date. True while it has to be looked at
    /// again without a session change to say so.
    async fn refresh(self: &Arc<Self>, group: &RunGroup, member: &RunGroupMember) -> bool {
        let chat_id = &member.chat_id;
        let session = self.sessions.session_status(chat_id);
        let live = session.as_ref().and_then(|s| match s.status {
            SessionStatus::Working => Some(RunGroupStatus::Running),
            SessionStatus::AwaitingInput => Some(RunGroupStatus::NeedsInput),
            _ => None,
        });
        if let Some(status) = live {
            lock(&self.read).remove(chat_id);
            if member.status != status || member.error.is_some() {
                self.change_member(chat_id, |member| {
                    member.status = status;
                    member.error = None;
                });
            }
            return false;
        }
        let mark = session_mark(session.as_ref());
        if lock(&self.read).get(chat_id) == Some(&mark) {
            return false;
        }
        let outcome = self
            .docs
            .chat_entries(chat_id)
            .and_then(|entries| Ok((entries, self.docs.open(chat_id)?.doc().read_commands()?)))
            .map(|(entries, commands)| outcome(&entries, &commands, session.as_ref()));
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(error) => {
                tracing::debug!(chat = %chat_id, %error, "run group candidate not readable yet");
                return true;
            }
        };
        if !outcome.status.is_settled() {
            // After a restart no session says how a wordless turn ended; the
            // saved result does.
            if session.is_none() && member.status.is_settled() {
                lock(&self.read).insert(chat_id.clone(), mark);
                return false;
            }
            // A launch failure has no command to wait for.
            return member.status != RunGroupStatus::Failed;
        }
        let changes = self.changes(chat_id, &group.base).await;
        self.change_member(chat_id, |member| {
            member.status = outcome.status;
            member.error = outcome.error;
            member.message = outcome.message;
            member.duration_ms = outcome.duration_ms;
            member.changes = changes.or(member.changes);
        });
        lock(&self.read).insert(chat_id.clone(), mark);
        // Reading usage scans the agents' logs; the result does not wait. The
        // scan is shared for a few seconds, so one made for a candidate that
        // finished just before this one misses it: read again after that.
        let (inner, chat_id) = (self.clone(), chat_id.clone());
        tokio::spawn(async move {
            for delay in [Duration::ZERO, USAGE_SETTLES] {
                tokio::time::sleep(delay).await;
                if let Some(cost) = inner.cost(&chat_id).await {
                    inner.change_member(&chat_id, |member| member.cost_usd = Some(cost));
                }
            }
        });
        false
    }

    async fn changes(&self, chat_id: &str, base: &str) -> Option<RunGroupChanges> {
        let cwd = self.workspace.chat(chat_id).ok()??.cwd?;
        // Until its worktree exists the chat still names the project folder.
        crate::workspace_host::linked_worktree_root(Path::new(&cwd))?;
        match crate::diff_sync::capture_diff_against(&self.repos, Path::new(&cwd), Some(base)).await
        {
            Ok(diff) => Some(RunGroupChanges {
                files: diff.files.len() as u32,
                additions: diff.additions,
                deletions: diff.deletions,
            }),
            Err(error) => {
                tracing::warn!(chat = %chat_id, %error, "run group changes not read");
                None
            }
        }
    }

    async fn cost(&self, chat_id: &str) -> Option<f64> {
        let device = self.docs.device_id();
        let records = self
            .usage
            .attributed(&self.workspace, device, false)
            .await
            .ok()?;
        let scope = zuse_protocol::usage::SummaryRequest {
            chat_id: Some(chat_id.to_owned()),
            ..Default::default()
        };
        zuse_usage::aggregate::scoped_summary(&records, &scope, false, Utc::now())
            .summary
            .cost_usd
    }
}

fn run_request(
    group: &RunGroup,
    request: &StartRunGroup,
    project: &str,
    config: &zuse_protocol::ChatConfig,
    model_options: Map<String, Value>,
) -> RunRequest {
    RunRequest {
        prompt: request.prompt.clone(),
        harness: Some(config.harness),
        model: config.model.clone(),
        reasoning: config.reasoning,
        model_options,
        cwd: project.to_owned(),
        sandbox: config.sandbox,
        plan: config.plan,
        auto_approve: config.sandbox == SandboxLevel::DangerFullAccess,
        resume: None,
        attachments: request.attachments.clone(),
        worktree: Some(WorktreeSpec {
            repo_path: project.to_owned(),
            base: group.base.clone(),
            space_id: Some(group.space_id.clone()),
        }),
        mcp: None,
    }
}

fn session_mark(session: Option<&Session>) -> SessionMark {
    (
        session.map(|s| s.status),
        session.and_then(|s| s.last_completed_turn.clone()),
        session.and_then(|s| s.last_urgent_at),
    )
}

#[derive(Debug, Default, PartialEq)]
struct Outcome {
    status: RunGroupStatus,
    error: Option<String>,
    message: Option<String>,
    duration_ms: Option<i64>,
}

/// What a candidate that is not working has to show, from its saved
/// conversation alone.
fn outcome(
    entries: &[SessionMessageEntry],
    commands: &[SessionCommandEntry],
    session: Option<&Session>,
) -> Outcome {
    let turn = entries
        .iter()
        .rposition(|entry| entry.role == MessageRole::User)
        .map_or(entries, |at| &entries[at + 1..]);
    let assistant = |entry: &&SessionMessageEntry| entry.role == MessageRole::Assistant;
    let message = turn.iter().rev().filter(assistant).find_map(|entry| {
        entry.parts.iter().rev().find_map(|part| match part {
            MessagePart::Text { text, .. } if !text.trim().is_empty() => {
                Some(text.trim().chars().take(MESSAGE_LIMIT).collect())
            }
            _ => None,
        })
    });
    let total: i64 = entries.iter().filter_map(|entry| entry.duration_ms).sum();
    let mut outcome = Outcome {
        message,
        duration_ms: (total > 0).then_some(total),
        ..Default::default()
    };
    let Some(last) = turn.iter().rev().find(assistant) else {
        // The latest run never reached the agent, or has not yet.
        let run = commands
            .iter()
            .rev()
            .find(|entry| matches!(entry.payload, SessionCommandPayload::Run { .. }));
        match run.map(|run| run.status) {
            Some(SessionCommandStatus::Pending) | None => {}
            Some(SessionCommandStatus::Applied) => {
                // A turn can end without the agent saying anything.
                let sent = turn_start(entries);
                let since = |at: chrono::DateTime<Utc>| at.timestamp_millis() >= sent;
                outcome.status = match session {
                    Some(s) if s.status == SessionStatus::Errored => RunGroupStatus::Failed,
                    Some(s) if s.last_completed_turn_at.is_some_and(since) => {
                        RunGroupStatus::Finished
                    }
                    Some(s) if s.status == SessionStatus::Idle && since(s.updated_at) => {
                        RunGroupStatus::Stopped
                    }
                    _ => RunGroupStatus::Running,
                };
            }
            Some(SessionCommandStatus::Rejected | SessionCommandStatus::Expired) => {
                outcome.status = RunGroupStatus::Failed;
                outcome.error = run.and_then(|run| run.resolution.clone());
            }
            Some(SessionCommandStatus::Superseded | SessionCommandStatus::Cancelled) => {
                outcome.status = RunGroupStatus::Stopped;
            }
        }
        return outcome;
    };
    if let Some(MessagePart::Error { message, .. }) = last.parts.last() {
        outcome.status = RunGroupStatus::Failed;
        outcome.error = Some(message.clone());
        return outcome;
    }
    outcome.status = match last.status {
        Some(MessageStatus::Streaming) => RunGroupStatus::Running,
        Some(MessageStatus::Aborted) => RunGroupStatus::Stopped,
        Some(MessageStatus::Complete) | None => {
            if session.is_some_and(|s| s.status == SessionStatus::Errored) {
                RunGroupStatus::Failed
            } else {
                RunGroupStatus::Finished
            }
        }
    };
    outcome
}

/// When the latest prompt was sent, in milliseconds.
fn turn_start(entries: &[SessionMessageEntry]) -> i64 {
    let prompt = |entry: &&SessionMessageEntry| entry.role == MessageRole::User;
    entries
        .iter()
        .rev()
        .find(prompt)
        .map_or(0, |entry| entry.created_at)
}

async fn follow(
    inner: Weak<Inner>,
    wake: Arc<Notify>,
    mut sessions: watch::Receiver<Vec<Session>>,
) {
    if let Some(inner) = inner.upgrade() {
        let unlaunched: Vec<_> = lock(&inner.state)
            .iter()
            .filter(|s| s.launch.is_some())
            .map(|s| s.group.id.clone())
            .collect();
        for id in unlaunched {
            if let Err(error) = inner.launch_saved(&id) {
                tracing::warn!(group = %id, %error, "run group launch not resumed");
            }
        }
    }
    loop {
        let mut again = false;
        {
            let Some(inner) = inner.upgrade() else {
                return;
            };
            let groups = inner.updates.borrow().clone();
            let chats: HashSet<String> = inner
                .workspace
                .read_chats()
                .unwrap_or_default()
                .into_iter()
                .filter(|chat| !chat.archived)
                .map(|chat| chat.id)
                .collect();
            for group in groups.iter().filter(|group| group.is_open()) {
                for member in &group.members {
                    if chats.contains(&member.chat_id) {
                        again |= inner.refresh(group, member).await;
                    }
                }
            }
        }
        tokio::select! {
            changed = sessions.changed() => if changed.is_err() { return },
            _ = wake.notified() => {}
            _ = tokio::time::sleep(POLL), if again => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(
        role: MessageRole,
        status: MessageStatus,
        parts: Vec<MessagePart>,
    ) -> SessionMessageEntry {
        SessionMessageEntry {
            id: "entry".into(),
            role,
            parts,
            created_at: 0,
            device_id: "device".into(),
            status: Some(status),
            continuation_of: None,
            duration_ms: Some(1_500),
        }
    }

    fn text(text: &str) -> MessagePart {
        MessagePart::Text {
            id: "t0".into(),
            text: text.into(),
        }
    }

    #[test]
    fn a_saved_conversation_says_how_its_last_turn_ended() {
        let ended =
            |status, parts| outcome(&[entry(MessageRole::Assistant, status, parts)], &[], None);
        let done = ended(MessageStatus::Complete, vec![text(" Added a test. ")]);
        assert_eq!(done.status, RunGroupStatus::Finished);
        assert_eq!(done.message.as_deref(), Some("Added a test."));
        assert_eq!(done.duration_ms, Some(1_500));
        let failed = ended(
            MessageStatus::Complete,
            vec![
                text("Working on it"),
                MessagePart::Error {
                    id: "e1".into(),
                    message: "Usage limit reached".into(),
                },
            ],
        );
        assert_eq!(failed.status, RunGroupStatus::Failed);
        assert_eq!(failed.error.as_deref(), Some("Usage limit reached"));
        assert_eq!(
            ended(MessageStatus::Aborted, vec![text("Half")]).status,
            RunGroupStatus::Stopped
        );
        // An earlier turn's answer is not this turn's.
        let follow_up = [
            entry(
                MessageRole::Assistant,
                MessageStatus::Complete,
                vec![text("Old")],
            ),
            entry(
                MessageRole::User,
                MessageStatus::Complete,
                vec![text("More")],
            ),
        ];
        let waiting = outcome(&follow_up, &[], None);
        assert_eq!(
            (waiting.status, waiting.message),
            (RunGroupStatus::Running, None)
        );
    }

    #[test]
    fn a_turn_that_ends_without_a_word_is_not_left_working() {
        let mut prompt = entry(MessageRole::User, MessageStatus::Complete, vec![text("Go")]);
        prompt.created_at = 2_000;
        let run: SessionCommandEntry = serde_json::from_value(serde_json::json!({
            "id": "run", "issuedBy": "device", "issuedAt": 2_000, "status": "applied",
            "payload": {
                "kind": "run",
                "messageId": "entry",
                "request": { "prompt": "Go", "cwd": "/tmp", "sandbox": "workspace-write" },
            },
        }))
        .unwrap();
        let status = |status: &str, updated: i64, completed: Option<i64>| {
            let at = |ms| chrono::DateTime::from_timestamp_millis(ms).unwrap();
            let session: Session = serde_json::from_value(serde_json::json!({
                "chatId": "chat", "deviceId": "device", "status": status, "startedAt": null,
                "updatedAt": at(updated), "lastCompletedTurnAt": completed.map(at),
            }))
            .unwrap();
            let (entries, commands) = (std::slice::from_ref(&prompt), std::slice::from_ref(&run));
            outcome(entries, commands, Some(&session)).status
        };
        assert_eq!(status("idle", 3_000, Some(3_000)), RunGroupStatus::Finished);
        assert_eq!(status("idle", 3_000, Some(1_000)), RunGroupStatus::Stopped);
        assert_eq!(status("errored", 3_000, None), RunGroupStatus::Failed);
        // The session still describes the turn before this prompt.
        assert_eq!(status("idle", 1_500, Some(1_000)), RunGroupStatus::Running);
    }
}
