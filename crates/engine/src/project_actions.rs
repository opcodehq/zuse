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
};

use crate::{EngineError, Terminals};

pub const MAX_PROJECT_ACTIONS: usize = 50;
pub const MAX_PROJECT_ACTION_NAME_CHARS: usize = 80;
pub const MAX_PROJECT_ACTION_COMMAND_BYTES: usize = 16 * 1024;
pub const MAX_PROJECT_ACTION_ID_BYTES: usize = 96;

const STORE_FILE: &str = "project-actions.json";
const STORE_VERSION: u32 = 1;
const PROJECT_FILE: &str = "zuse.json";
const MAX_PROJECT_FILE_BYTES: u64 = 256 * 1024;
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
}

struct ProjectActionsStoreInner {
    path: PathBuf,
    state: Mutex<ProjectActionsFile>,
    setup_handoffs: Mutex<HashMap<String, StoredSetupHandoff>>,
    /// Worktree preparation phase per in-flight Run command, until its setup
    /// handoff completes. Same non-durable contract as the handoffs.
    worktree_progress: Mutex<HashMap<String, (String, zuse_protocol::WorktreeProgress)>>,
}

/// Account-scoped storage for executable project Actions.
#[derive(Clone)]
pub struct ProjectActionsStore {
    inner: Arc<ProjectActionsStoreInner>,
}

impl ProjectActionsStore {
    pub fn open(profile_store_root: &Path) -> Result<Self, EngineError> {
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
        let actions = self.actions(space_id, project_root)?;
        Ok(snapshot_from_actions(space_id, project_root, actions))
    }

    pub fn upsert(
        &self,
        space_id: &str,
        project_root: &Path,
        action_id: Option<&str>,
        draft: ProjectActionDraft,
    ) -> Result<ProjectActionsSnapshot, EngineError> {
        let draft = normalize_draft(draft)?;
        let root = root_string(project_root);
        let actions = {
            let mut state = lock(&self.inner.state);
            let mut next = state.clone();
            let project = next
                .projects
                .entry(space_id.to_string())
                .or_insert_with(|| StoredProjectActions {
                    project_root: root.clone(),
                    actions: Vec::new(),
                });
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

            let id = action_id
                .map(str::to_string)
                .unwrap_or_else(|| unique_action_id(&draft.name, &project.actions));
            let action = ProjectAction {
                id,
                name: draft.name,
                command: draft.command,
                icon: draft.icon,
                run_on_worktree_create: draft.run_on_worktree_create,
            };
            if index == project.actions.len() {
                project.actions.push(action);
            } else {
                project.actions[index] = action;
            }
            let actions = project.actions.clone();
            persist(&self.inner.path, &next)?;
            *state = next;
            actions
        };
        Ok(snapshot_from_actions(space_id, project_root, actions))
    }

    pub fn delete(
        &self,
        space_id: &str,
        project_root: &Path,
        action_id: &str,
    ) -> Result<ProjectActionsSnapshot, EngineError> {
        let actions = {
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
            let actions = project.actions.clone();
            persist(&self.inner.path, &next)?;
            *state = next;
            actions
        };
        Ok(snapshot_from_actions(space_id, project_root, actions))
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
        .or_else(|| actions.iter().find(|action| !action.run_on_worktree_create))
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
    launch_project_action_with_environment(terminals, action, project_root, cwd, cols, rows, false)
}

/// Launch the setup Action for a newly created worktree. Setup always exposes
/// both reserved paths, even if a future repository backend returns aliases.
pub fn launch_project_setup_action(
    terminals: &Terminals,
    action: &ProjectAction,
    project_root: &Path,
    worktree: &Path,
    cols: u16,
    rows: u16,
) -> Result<ProjectActionRun, EngineError> {
    launch_project_action_with_environment(
        terminals,
        action,
        project_root,
        worktree,
        cols,
        rows,
        true,
    )
}

fn launch_project_action_with_environment(
    terminals: &Terminals,
    action: &ProjectAction,
    project_root: &Path,
    cwd: &Path,
    cols: u16,
    rows: u16,
    always_include_worktree: bool,
) -> Result<ProjectActionRun, EngineError> {
    let mut environment =
        HashMap::from([("ZUSE_PROJECT_ROOT".to_string(), root_string(project_root))]);
    if always_include_worktree || cwd != project_root {
        environment.insert("ZUSE_WORKTREE_PATH".to_string(), root_string(cwd));
    }
    let session = terminals.open_with_command(
        &root_string(cwd),
        cols,
        rows,
        &environment,
        &action.command,
    )?;
    Ok(ProjectActionRun {
        action_id: action.id.clone(),
        action_name: action.name.clone(),
        terminal: session,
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
    Ok(ProjectActionDraft {
        name,
        command,
        icon: draft.icon,
        run_on_worktree_create: draft.run_on_worktree_create,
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
    actions: Vec<ProjectFileAction>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProjectFileAction {
    name: String,
    command: String,
    icon: ProjectActionIcon,
    #[serde(default)]
    run_on_worktree_create: bool,
}

fn snapshot_from_actions(
    space_id: &str,
    project_root: &Path,
    actions: Vec<ProjectAction>,
) -> ProjectActionsSnapshot {
    let (mut importable_actions, project_file_issue) = read_project_file(project_root);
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
    }
}

fn read_project_file(project_root: &Path) -> (Vec<ProjectActionDraft>, Option<String>) {
    let path = project_root.join(PROJECT_FILE);
    let file = match open_project_file(&path) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return (Vec::new(), None),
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
        };
        match normalize_draft(draft) {
            Ok(draft) => actions.push(draft),
            Err(err) => return project_file_issue(err.to_string()),
        }
    }
    (actions, None)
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

fn project_file_issue(message: String) -> (Vec<ProjectActionDraft>, Option<String>) {
    (Vec::new(), Some(format!("Invalid zuse.json: {message}")))
}
