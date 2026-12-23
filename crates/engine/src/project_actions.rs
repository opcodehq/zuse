//! Host-local project Actions and explicit `zuse.json` imports.
//!
//! Commands are intentionally stored outside the synced workspace registry. The
//! owning engine is the only authority that can persist or execute them.

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zuse_protocol::{
    ProjectAction, ProjectActionDraft, ProjectActionIcon, ProjectActionRun, ProjectActionsSnapshot,
    ProjectEnvironment, ProjectEnvironmentSettings, Space, WorktreeEnvironment, WorktreeTeardown,
};

use crate::terminals::CommandEnd;
use crate::worktree_environment::{self, WorktreeEnvironments};
use crate::{EngineError, Terminals};

pub const MAX_PROJECT_ACTIONS: usize = 50;
pub const MAX_PROJECT_ACTION_NAME_CHARS: usize = 80;
pub const MAX_PROJECT_ACTION_COMMAND_BYTES: usize = 16 * 1024;
pub const MAX_PROJECT_ACTION_ID_BYTES: usize = 96;

const STORE_FILE: &str = "project-actions.json";
const STORE_VERSION: u32 = 1;
const PROJECT_FILE: &str = "zuse.json";
const MAX_PROJECT_FILE_BYTES: u64 = 256 * 1024;
/// Enough to stop containers; short enough that an archive does not seem stuck.
const TEARDOWN_TIMEOUT: Duration = Duration::from_secs(120);
const SETUP_HANDOFF_TTL: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Clone)]
pub struct ProjectActionSetupHandoff {
    pub setup_action: Option<ProjectActionRun>,
    pub setup_error: Option<String>,
}

struct StoredSetupHandoff {
    chat_id: String,
    completed_at: Instant,
    outcome: ProjectActionSetupHandoff,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectActionsFile {
    version: u32,
    #[serde(default)]
    projects: BTreeMap<String, StoredProjectActions>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredProjectActions {
    project_root: String,
    #[serde(default)]
    actions: Vec<ProjectAction>,
    /// Used instead of the `worktree` section of `zuse.json`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    environment: Option<ProjectEnvironment>,
}

impl StoredProjectActions {
    fn new(project_root: &Path) -> Self {
        Self {
            project_root: root_string(project_root),
            actions: Vec::new(),
            environment: None,
        }
    }

    fn is_for(&self, project_root: &Path) -> bool {
        let stored = Path::new(&self.project_root);
        stored == project_root
            || std::fs::canonicalize(stored)
                .is_ok_and(|stored| std::fs::canonicalize(project_root).is_ok_and(|p| p == stored))
    }
}

struct ProjectActionsStoreInner {
    path: PathBuf,
    state: Mutex<ProjectActionsFile>,
    setup_handoffs: Mutex<HashMap<String, StoredSetupHandoff>>,
    /// Worktree preparation phase per in-flight Run command, until its setup
    /// handoff completes. Same non-durable contract as the handoffs.
    worktree_progress: Mutex<HashMap<String, (String, zuse_protocol::WorktreeProgress)>>,
    environments: WorktreeEnvironments,
}

/// Account-scoped storage for executable project Actions.
#[derive(Clone)]
pub struct ProjectActionsStore {
    inner: Arc<ProjectActionsStoreInner>,
}

impl ProjectActionsStore {
    /// `device_root` holds what all profiles on this computer share.
    pub fn open(profile_store_root: &Path, device_root: &Path) -> Result<Self, EngineError> {
        std::fs::create_dir_all(profile_store_root)?;
        let path = profile_store_root.join(STORE_FILE);
        let state = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<ProjectActionsFile>(&bytes) {
                Ok(file) if file.version == STORE_VERSION => file,
                Ok(file) => {
                    tracing::warn!(
                        path = %path.display(),
                        version = file.version,
                        "unsupported project Actions store version; starting empty"
                    );
                    empty_file()
                }
                Err(err) => {
                    tracing::warn!(
                        path = %path.display(),
                        error = %err,
                        "invalid project Actions store; starting empty"
                    );
                    empty_file()
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => empty_file(),
            Err(err) => return Err(err.into()),
        };
        Ok(Self {
            inner: Arc::new(ProjectActionsStoreInner {
                path,
                state: Mutex::new(state),
                setup_handoffs: Mutex::new(HashMap::new()),
                worktree_progress: Mutex::new(HashMap::new()),
                environments: WorktreeEnvironments::open(device_root),
            }),
        })
    }

    pub fn actions(
        &self,
        space_id: &str,
        project_root: &Path,
    ) -> Result<Vec<ProjectAction>, EngineError> {
        let state = lock(&self.inner.state);
        let Some(project) = state.projects.get(space_id) else {
            return Ok(Vec::new());
        };
        ensure_project_root(project, project_root)?;
        Ok(project.actions.clone())
    }

    pub fn snapshot(
        &self,
        space_id: &str,
        project_root: &Path,
    ) -> Result<ProjectActionsSnapshot, EngineError> {
        let project = {
            let state = lock(&self.inner.state);
            match state.projects.get(space_id) {
                Some(project) => {
                    ensure_project_root(project, project_root)?;
                    project.clone()
                }
                None => StoredProjectActions::new(project_root),
            }
        };
        Ok(snapshot_of(space_id, project_root, project))
    }

    /// Save the project's worktree settings, or `None` to follow `zuse.json`.
    pub fn set_environment(
        &self,
        space_id: &str,
        project_root: &Path,
        environment: Option<ProjectEnvironment>,
    ) -> Result<ProjectActionsSnapshot, EngineError> {
        let environment = environment
            .map(worktree_environment::validate)
            .transpose()?;
        let project = {
            let mut state = lock(&self.inner.state);
            let mut next = state.clone();
            let project = next
                .projects
                .entry(space_id.to_string())
                .or_insert_with(|| StoredProjectActions::new(project_root));
            ensure_project_root(project, project_root)?;
            project.environment = environment;
            let project = project.clone();
            persist(&self.inner.path, &next)?;
            *state = next;
            project
        };
        Ok(snapshot_of(space_id, project_root, project))
    }

    /// What is saved for one project. Never found by folder alone: a removed
    /// project keeps its entry, and its folder may since have been added again.
    fn saved(&self, space_id: Option<&str>, project_root: &Path) -> Option<StoredProjectActions> {
        let project = lock(&self.inner.state).projects.get(space_id?).cloned()?;
        project.is_for(project_root).then_some(project)
    }

    fn environment_for(&self, space_id: Option<&str>, project_root: &Path) -> ProjectEnvironment {
        let saved = self
            .saved(space_id, project_root)
            .and_then(|project| project.environment);
        saved
            .or_else(|| read_project_file(project_root).environment)
            .unwrap_or_else(worktree_environment::default_environment)
    }

    /// Reserve ports for a new worktree and copy the project's files into it.
    /// Runs before its setup action and its first agent.
    pub async fn prepare_worktree(
        &self,
        space_id: Option<&str>,
        project_root: &Path,
        worktree: &Path,
    ) -> Result<WorktreeEnvironment, EngineError> {
        self.on_environments(
            space_id,
            project_root,
            worktree,
            |environments, project, worktree, settings| {
                environments.prepare(project, worktree, settings)
            },
        )
        .await
    }

    /// Reserve ports for a worktree whose files are already in place: one that
    /// was restored, or created before worktrees had ports.
    pub async fn ensure_worktree(
        &self,
        space_id: Option<&str>,
        project_root: &Path,
        worktree: &Path,
    ) -> Result<WorktreeEnvironment, EngineError> {
        self.on_environments(
            space_id,
            project_root,
            worktree,
            |environments, project, worktree, settings| {
                environments.ensure(project, worktree, settings)
            },
        )
        .await
    }

    /// Worktrees created before they had ports get theirs once, in the
    /// background so start-up does not wait for it. `spaces` are this
    /// computer's current projects.
    pub(crate) fn reserve_for_existing_worktrees(
        self,
        archives: crate::archives::Archives,
        spaces: Vec<Space>,
    ) {
        tokio::task::spawn_blocking(move || {
            for (project, worktree) in archives.present_worktrees() {
                if matches!(self.inner.environments.get(&worktree), Ok(Some(_))) {
                    continue;
                }
                let space = space_at(&spaces, &project).map(|space| space.id.as_str());
                let settings = self.environment_for(space, &project);
                if let Err(error) = self
                    .inner
                    .environments
                    .ensure(&project, &worktree, &settings)
                {
                    tracing::warn!(worktree = %worktree.display(), %error, "worktree has no ports");
                }
            }
        });
    }

    async fn on_environments(
        &self,
        space_id: Option<&str>,
        project_root: &Path,
        worktree: &Path,
        work: impl FnOnce(
            &WorktreeEnvironments,
            &Path,
            &Path,
            &ProjectEnvironment,
        ) -> Result<WorktreeEnvironment, EngineError>
        + Send
        + 'static,
    ) -> Result<WorktreeEnvironment, EngineError> {
        let store = self.clone();
        let space_id = space_id.map(str::to_owned);
        let (project_root, worktree) = (project_root.to_path_buf(), worktree.to_path_buf());
        tokio::task::spawn_blocking(move || {
            let settings = store.environment_for(space_id.as_deref(), &project_root);
            work(
                &store.inner.environments,
                &project_root,
                &worktree,
                &settings,
            )
        })
        .await
        .map_err(|error| EngineError::Other(error.to_string()))?
    }

    pub fn environments(&self) -> &WorktreeEnvironments {
        &self.inner.environments
    }

    /// The action that runs before one of the project's worktrees is removed.
    pub fn teardown_action(&self, space_id: &str, project_root: &Path) -> Option<ProjectAction> {
        self.saved(Some(space_id), project_root)?
            .actions
            .into_iter()
            .find(|action| action.run_on_worktree_remove)
    }

    pub fn upsert(
        &self,
        space_id: &str,
        project_root: &Path,
        action_id: Option<&str>,
        draft: ProjectActionDraft,
    ) -> Result<ProjectActionsSnapshot, EngineError> {
        let draft = normalize_draft(draft)?;
        let project = {
            let mut state = lock(&self.inner.state);
            let mut next = state.clone();
            let project = next
                .projects
                .entry(space_id.to_string())
                .or_insert_with(|| StoredProjectActions::new(project_root));
            ensure_project_root(project, project_root)?;

            let index = match action_id {
                Some(action_id) => project
                    .actions
                    .iter()
                    .position(|action| action.id == action_id)
                    .ok_or_else(|| EngineError::Other("Project action not found".into()))?,
                None => {
                    if project.actions.len() >= MAX_PROJECT_ACTIONS {
                        return Err(EngineError::Other(format!(
                            "A project can have at most {MAX_PROJECT_ACTIONS} actions"
                        )));
                    }
                    project.actions.len()
                }
            };

            if draft.run_on_worktree_create {
                for action in &mut project.actions {
                    action.run_on_worktree_create = false;
                }
            }
            if draft.run_on_worktree_remove {
                for action in &mut project.actions {
                    action.run_on_worktree_remove = false;
                }
            }

            let id = action_id
                .map(str::to_string)
                .unwrap_or_else(|| unique_action_id(&draft.name, &project.actions));
            let action = ProjectAction {
                id,
                name: draft.name,
                command: draft.command,
                icon: draft.icon,
                run_on_worktree_create: draft.run_on_worktree_create,
                run_on_worktree_remove: draft.run_on_worktree_remove,
            };
            if index == project.actions.len() {
                project.actions.push(action);
            } else {
                project.actions[index] = action;
            }
            let project = project.clone();
            persist(&self.inner.path, &next)?;
            *state = next;
            project
        };
        Ok(snapshot_of(space_id, project_root, project))
    }

    pub fn delete(
        &self,
        space_id: &str,
        project_root: &Path,
        action_id: &str,
    ) -> Result<ProjectActionsSnapshot, EngineError> {
        let project = {
            let mut state = lock(&self.inner.state);
            let mut next = state.clone();
            let project = next
                .projects
                .get_mut(space_id)
                .ok_or_else(|| EngineError::Other("Project action not found".into()))?;
            ensure_project_root(project, project_root)?;
            let before = project.actions.len();
            project.actions.retain(|action| action.id != action_id);
            if project.actions.len() == before {
                return Err(EngineError::Other("Project action not found".into()));
            }
            let project = project.clone();
            persist(&self.inner.path, &next)?;
            *state = next;
            project
        };
        Ok(snapshot_of(space_id, project_root, project))
    }

    pub fn action(
        &self,
        space_id: &str,
        project_root: &Path,
        action_id: &str,
    ) -> Result<Option<ProjectAction>, EngineError> {
        Ok(self
            .actions(space_id, project_root)?
            .into_iter()
            .find(|action| action.id == action_id))
    }

    pub fn setup_action(
        &self,
        space_id: &str,
        project_root: &Path,
    ) -> Result<Option<ProjectAction>, EngineError> {
        Ok(self
            .actions(space_id, project_root)?
            .into_iter()
            .find(|action| action.run_on_worktree_create))
    }

    /// Publish the non-durable UI handoff for setup launched while the durable
    /// Run command is drained. The command remains the source of truth; this
    /// cache only lets the sender attach the resulting terminal.
    pub fn complete_setup_handoff(
        &self,
        command_id: &str,
        chat_id: &str,
        outcome: ProjectActionSetupHandoff,
    ) {
        self.clear_worktree_progress(command_id);
        let mut handoffs = lock(&self.inner.setup_handoffs);
        prune_setup_handoffs(&mut handoffs);
        handoffs.insert(
            command_id.to_string(),
            StoredSetupHandoff {
                chat_id: chat_id.to_string(),
                completed_at: Instant::now(),
                outcome,
            },
        );
    }

    pub fn take_setup_handoff(
        &self,
        command_id: &str,
        chat_id: &str,
    ) -> Option<ProjectActionSetupHandoff> {
        let mut handoffs = lock(&self.inner.setup_handoffs);
        prune_setup_handoffs(&mut handoffs);
        if handoffs.get(command_id)?.chat_id != chat_id {
            return None;
        }
        handoffs.remove(command_id).map(|stored| stored.outcome)
    }
}

impl ProjectActionsStore {
    /// Publish where the host is in materializing a Run's worktree.
    pub fn set_worktree_progress(
        &self,
        command_id: &str,
        chat_id: &str,
        progress: zuse_protocol::WorktreeProgress,
    ) {
        lock(&self.inner.worktree_progress)
            .insert(command_id.to_string(), (chat_id.to_string(), progress));
    }

    pub fn clear_worktree_progress(&self, command_id: &str) {
        lock(&self.inner.worktree_progress).remove(command_id);
    }

    /// Clears `command_id`'s worktree progress when dropped.
    pub fn worktree_progress_scope(&self, command_id: &str) -> WorktreeProgressScope {
        WorktreeProgressScope {
            store: self.clone(),
            command_id: command_id.to_string(),
        }
    }

    pub fn worktree_progress(
        &self,
        command_id: &str,
        chat_id: &str,
    ) -> Option<zuse_protocol::WorktreeProgress> {
        lock(&self.inner.worktree_progress)
            .get(command_id)
            .filter(|(owner, _)| owner == chat_id)
            .map(|(_, progress)| progress.clone())
    }
}

pub struct WorktreeProgressScope {
    store: ProjectActionsStore,
    command_id: String,
}

impl Drop for WorktreeProgressScope {
    fn drop(&mut self) {
        self.store.clear_worktree_progress(&self.command_id);
    }
}

fn prune_setup_handoffs(handoffs: &mut HashMap<String, StoredSetupHandoff>) {
    handoffs.retain(|_, handoff| handoff.completed_at.elapsed() < SETUP_HANDOFF_TTL);
}

pub fn preferred_action<'a>(
    actions: &'a [ProjectAction],
    preferred_id: Option<&str>,
) -> Option<&'a ProjectAction> {
    preferred_id
        .and_then(|id| actions.iter().find(|action| action.id == id))
        .or_else(|| {
            actions
                .iter()
                .find(|action| !action.run_on_worktree_create && !action.run_on_worktree_remove)
        })
        .or_else(|| actions.first())
}

/// Launch a saved Action in a fresh managed terminal using only host-resolved
/// paths and environment values.
pub fn launch_project_action(
    terminals: &Terminals,
    action: &ProjectAction,
    project_root: &Path,
    cwd: &Path,
    cols: u16,
    rows: u16,
) -> Result<ProjectActionRun, EngineError> {
    launch_project_action_with_environment(terminals, action, project_root, cwd, cols, rows, None)
}

/// Launch the setup Action for a newly created worktree. Setup always exposes
/// both reserved paths, even if a future repository backend returns aliases,
/// and starts by saying which ports and files the worktree got.
pub fn launch_project_setup_action(
    terminals: &Terminals,
    action: &ProjectAction,
    project_root: &Path,
    worktree: &Path,
    environment: Option<&WorktreeEnvironment>,
    cols: u16,
    rows: u16,
) -> Result<ProjectActionRun, EngineError> {
    let intro = environment.and_then(worktree_environment::summary);
    launch_project_action_with_environment(
        terminals,
        action,
        project_root,
        worktree,
        cols,
        rows,
        Some(intro.as_deref().unwrap_or_default()),
    )
}

fn launch_project_action_with_environment(
    terminals: &Terminals,
    action: &ProjectAction,
    project_root: &Path,
    cwd: &Path,
    cols: u16,
    rows: u16,
    setup_intro: Option<&str>,
) -> Result<ProjectActionRun, EngineError> {
    let mut environment =
        HashMap::from([("ZUSE_PROJECT_ROOT".to_string(), root_string(project_root))]);
    if setup_intro.is_some() || cwd != project_root {
        environment.insert("ZUSE_WORKTREE_PATH".to_string(), root_string(cwd));
    }
    let session = terminals.open_with_command(
        &root_string(cwd),
        cols,
        rows,
        &environment,
        &action.command,
        setup_intro.filter(|intro| !intro.is_empty()),
    )?;
    Ok(ProjectActionRun {
        action_id: action.id.clone(),
        action_name: action.name.clone(),
        terminal: session,
    })
}

/// Run a project's teardown action to its end in the worktree being removed.
/// Never fails the caller: what went wrong is part of the result.
pub(crate) async fn run_project_teardown(
    terminals: &Terminals,
    action: &ProjectAction,
    project_root: &Path,
    worktree: &Path,
    owner: &str,
) -> WorktreeTeardown {
    run_teardown_within(
        terminals,
        action,
        project_root,
        worktree,
        owner,
        TEARDOWN_TIMEOUT,
    )
    .await
}

async fn run_teardown_within(
    terminals: &Terminals,
    action: &ProjectAction,
    project_root: &Path,
    worktree: &Path,
    owner: &str,
    timeout: Duration,
) -> WorktreeTeardown {
    let environment = HashMap::from([
        ("ZUSE_PROJECT_ROOT".to_string(), root_string(project_root)),
        ("ZUSE_WORKTREE_PATH".to_string(), root_string(worktree)),
    ]);
    let result = terminals
        .run_to_end(
            owner,
            "Teardown",
            &root_string(worktree),
            &environment,
            &action.command,
            timeout,
        )
        .await;
    let (terminal_id, error) = match result {
        Ok((terminal, CommandEnd::Exited(0))) => (Some(terminal.id), None),
        Ok((terminal, CommandEnd::Exited(code))) => (
            Some(terminal.id),
            Some(format!("exited with status {code}")),
        ),
        Ok((terminal, CommandEnd::TimedOut)) => (
            Some(terminal.id),
            Some(format!("stopped after {} seconds", timeout.as_secs())),
        ),
        Err(error) => (None, Some(error.to_string())),
    };
    if let Some(error) = &error {
        tracing::warn!(worktree = %worktree.display(), %error, "teardown action failed");
    }
    WorktreeTeardown {
        action_name: action.name.clone(),
        error,
        terminal_id,
    }
}

/// The project at a folder, for callers that only know its path.
pub(crate) fn space_at<'a>(spaces: &'a [Space], project_root: &Path) -> Option<&'a Space> {
    let root = std::fs::canonicalize(project_root).ok();
    spaces.iter().find(|space| {
        Path::new(&space.path) == project_root
            || (root.is_some() && std::fs::canonicalize(&space.path).ok() == root)
    })
}

fn empty_file() -> ProjectActionsFile {
    ProjectActionsFile {
        version: STORE_VERSION,
        projects: BTreeMap::new(),
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn root_string(project_root: &Path) -> String {
    project_root.to_string_lossy().to_string()
}

fn ensure_project_root(
    project: &StoredProjectActions,
    project_root: &Path,
) -> Result<(), EngineError> {
    if project.project_root == root_string(project_root) {
        Ok(())
    } else {
        Err(EngineError::Other(
            "Project identity no longer matches its stored action configuration".into(),
        ))
    }
}

fn normalize_draft(draft: ProjectActionDraft) -> Result<ProjectActionDraft, EngineError> {
    let name = draft.name.trim().to_string();
    if name.is_empty() {
        return Err(EngineError::Other("Action name is required".into()));
    }
    if name.chars().count() > MAX_PROJECT_ACTION_NAME_CHARS {
        return Err(EngineError::Other(format!(
            "Action name must not exceed {MAX_PROJECT_ACTION_NAME_CHARS} characters"
        )));
    }
    let command = draft.command.trim().to_string();
    if command.is_empty() {
        return Err(EngineError::Other("Action command is required".into()));
    }
    if command.len() > MAX_PROJECT_ACTION_COMMAND_BYTES {
        return Err(EngineError::Other(format!(
            "Action command must not exceed {MAX_PROJECT_ACTION_COMMAND_BYTES} bytes"
        )));
    }
    if draft.run_on_worktree_create && draft.run_on_worktree_remove {
        return Err(EngineError::Other(
            "An action runs when a worktree is created or removed, not both".into(),
        ));
    }
    Ok(ProjectActionDraft {
        name,
        command,
        icon: draft.icon,
        run_on_worktree_create: draft.run_on_worktree_create,
        run_on_worktree_remove: draft.run_on_worktree_remove,
    })
}

fn unique_action_id(name: &str, actions: &[ProjectAction]) -> String {
    let mut slug = String::new();
    let mut needs_separator = false;
    for ch in name.chars().flat_map(char::to_lowercase) {
        if ch.is_alphanumeric() {
            if needs_separator && !slug.is_empty() {
                slug.push('-');
            }
            needs_separator = false;
            slug.push(ch);
        } else {
            needs_separator = true;
        }
    }
    if slug.is_empty() {
        slug.push_str("action");
    }
    truncate_utf8(&mut slug, MAX_PROJECT_ACTION_ID_BYTES);
    if !actions.iter().any(|action| action.id == slug) {
        return slug;
    }
    for suffix in 2usize.. {
        let suffix = format!("-{suffix}");
        let mut candidate = slug.clone();
        truncate_utf8(
            &mut candidate,
            MAX_PROJECT_ACTION_ID_BYTES.saturating_sub(suffix.len()),
        );
        candidate.push_str(&suffix);
        if !actions.iter().any(|action| action.id == candidate) {
            return candidate;
        }
    }
    unreachable!("the numeric action id suffix space is unbounded")
}

fn truncate_utf8(value: &mut String, max_bytes: usize) {
    if value.len() <= max_bytes {
        return;
    }
    let mut boundary = max_bytes;
    while !value.is_char_boundary(boundary) {
        boundary -= 1;
    }
    value.truncate(boundary);
    while value.ends_with('-') {
        value.pop();
    }
}

fn persist(path: &Path, file: &ProjectActionsFile) -> Result<(), EngineError> {
    let mut bytes = serde_json::to_vec_pretty(file)
        .map_err(|err| EngineError::Other(format!("serialize project Actions: {err}")))?;
    bytes.push(b'\n');
    let parent = path
        .parent()
        .ok_or_else(|| EngineError::Other("Project Actions store has no parent".into()))?;
    std::fs::create_dir_all(parent)?;
    let temp_path = parent.join(format!(".{STORE_FILE}.tmp-{}", Uuid::new_v4()));
    let result = (|| -> Result<(), EngineError> {
        let mut temp = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temp_path)?;
        temp.write_all(&bytes)?;
        temp.sync_all()?;
        std::fs::rename(&temp_path, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp_path);
    }
    result
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectFile {
    #[serde(default)]
    actions: Vec<ProjectFileAction>,
    #[serde(default)]
    worktree: Option<ProjectFileWorktree>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProjectFileWorktree {
    #[serde(default)]
    ports: Option<u16>,
    #[serde(default)]
    copy_files: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProjectFileAction {
    name: String,
    command: String,
    icon: ProjectActionIcon,
    #[serde(default)]
    run_on_worktree_create: bool,
    #[serde(default)]
    run_on_worktree_remove: bool,
}

/// What `zuse.json` offers. An invalid file offers nothing but the reason.
#[derive(Default)]
struct ProjectFileContents {
    actions: Vec<ProjectActionDraft>,
    environment: Option<ProjectEnvironment>,
    issue: Option<String>,
}

fn snapshot_of(
    space_id: &str,
    project_root: &Path,
    project: StoredProjectActions,
) -> ProjectActionsSnapshot {
    let StoredProjectActions {
        actions,
        environment: saved,
        ..
    } = project;
    let ProjectFileContents {
        actions: mut importable_actions,
        environment: from_file,
        issue: project_file_issue,
    } = read_project_file(project_root);
    importable_actions.retain(|candidate| {
        !actions.iter().any(|saved| {
            saved.command == candidate.command
                || saved.name.to_lowercase() == candidate.name.to_lowercase()
        })
    });
    ProjectActionsSnapshot {
        space_id: space_id.to_string(),
        actions,
        importable_actions,
        project_file_issue,
        environment: Some(ProjectEnvironmentSettings {
            saved: saved.is_some(),
            in_project_file: from_file.is_some(),
            environment: saved
                .or(from_file)
                .unwrap_or_else(worktree_environment::default_environment),
        }),
    }
}

fn read_project_file(project_root: &Path) -> ProjectFileContents {
    let path = project_root.join(PROJECT_FILE);
    let file = match open_project_file(&path) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return ProjectFileContents::default();
        }
        Err(err) => return project_file_issue(format!("could not read file: {err}")),
    };
    let bytes = match read_project_file_bytes(file) {
        Ok(bytes) => bytes,
        Err(err) => return project_file_issue(err),
    };
    let file: ProjectFile = match serde_json::from_slice(&bytes) {
        Ok(file) => file,
        Err(err) => return project_file_issue(format!("invalid JSON: {err}")),
    };
    if file.actions.len() > MAX_PROJECT_ACTIONS {
        return project_file_issue(format!(
            "file contains more than {MAX_PROJECT_ACTIONS} actions"
        ));
    }
    let mut actions = Vec::with_capacity(file.actions.len());
    for action in file.actions {
        let draft = ProjectActionDraft {
            name: action.name,
            command: action.command,
            icon: action.icon,
            run_on_worktree_create: action.run_on_worktree_create,
            run_on_worktree_remove: action.run_on_worktree_remove,
        };
        match normalize_draft(draft) {
            Ok(draft) => actions.push(draft),
            Err(err) => return project_file_issue(err.to_string()),
        }
    }
    let environment = file.worktree.map(|worktree| {
        worktree_environment::validate(ProjectEnvironment {
            port_count: worktree
                .ports
                .unwrap_or(worktree_environment::DEFAULT_PORT_COUNT),
            copy_files: worktree.copy_files,
        })
    });
    match environment.transpose() {
        Ok(environment) => ProjectFileContents {
            actions,
            environment,
            issue: None,
        },
        Err(err) => project_file_issue(err.to_string()),
    }
}

fn open_project_file(path: &Path) -> std::io::Result<std::fs::File> {
    // Reject known special files before opening them. The handle check below
    // is still required: the repository can replace this path after metadata.
    // Windows metadata itself opens the target, so use the controlled open there.
    #[cfg(not(windows))]
    if !std::fs::metadata(path)?.is_file() {
        return Err(std::io::Error::other("expected a regular file"));
    }
    open_regular_project_file(path)
}

fn open_regular_project_file(path: &Path) -> std::io::Result<std::fs::File> {
    let invalid = || std::io::Error::other("expected a regular file");
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // A concurrent replacement with a FIFO must not wait for a writer.
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION;
        // An untrusted path may resolve to a pipe; do not allow its server to
        // impersonate this process even though we reject the resulting handle.
        options.security_qos_flags(SECURITY_IDENTIFICATION);
    }
    let file = options.open(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{FILE_TYPE_DISK, GetFileType};
        // Windows metadata attributes alone do not distinguish all devices.
        // SAFETY: the handle belongs to the live File and is only queried.
        if unsafe { GetFileType(file.as_raw_handle()) } != FILE_TYPE_DISK {
            return Err(invalid());
        }
    }
    if !file.metadata()?.is_file() {
        return Err(invalid());
    }
    Ok(file)
}

fn read_project_file_bytes(reader: impl Read) -> Result<Vec<u8>, String> {
    // Bound the actual read, even if the file grows or reports an inaccurate
    // size. The extra byte detects overflow without accepting truncated JSON.
    let mut bytes = Vec::new();
    reader
        .take(MAX_PROJECT_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| format!("could not read file: {err}"))?;
    if bytes.len() as u64 > MAX_PROJECT_FILE_BYTES {
        return Err(format!(
            "file exceeds the {MAX_PROJECT_FILE_BYTES} byte limit"
        ));
    }
    Ok(bytes)
}

fn project_file_issue(message: String) -> ProjectFileContents {
    ProjectFileContents {
        issue: Some(format!("Invalid zuse.json: {message}")),
        ..ProjectFileContents::default()
    }
}

#[cfg(test)]
#[path = "project_actions/tests.rs"]
mod tests;
