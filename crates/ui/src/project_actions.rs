//! Viewport-local state for host-owned project Actions.

use std::collections::HashMap;

use gpui::{Entity, Subscription, Task};
use zuse_protocol::{ProjectAction, ProjectActionDraft, ProjectActionIcon, ProjectActionsSnapshot};

use crate::composer::ComposerInput;
use crate::popover;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProjectActionsKey {
    pub device_id: String,
    pub space_id: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ProjectActionsStatus {
    Idle,
    Loading,
    Ready(ProjectActionsSnapshot),
    Saving(ProjectActionsSnapshot),
    Unavailable {
        snapshot: Option<ProjectActionsSnapshot>,
        message: String,
    },
    Unsupported,
}

impl ProjectActionsStatus {
    pub fn snapshot(&self) -> Option<&ProjectActionsSnapshot> {
        match self {
            Self::Ready(snapshot) | Self::Saving(snapshot) => Some(snapshot),
            Self::Unavailable {
                snapshot: Some(snapshot),
                ..
            } => Some(snapshot),
            Self::Idle
            | Self::Loading
            | Self::Unavailable { snapshot: None, .. }
            | Self::Unsupported => None,
        }
    }

    pub fn can_run(&self) -> bool {
        matches!(self, Self::Ready(_))
    }
}

pub struct ProjectActionEditor {
    pub key: ProjectActionsKey,
    pub action_id: Option<String>,
    pub name: Entity<ComposerInput>,
    pub command: Entity<ComposerInput>,
    pub icon: ProjectActionIcon,
    pub run_on_worktree_create: bool,
    pub run_on_worktree_remove: bool,
    pub error: Option<String>,
    pub saving: bool,
    pub focus_pending: bool,
    pub confirm_delete: bool,
    pub _name_events: Subscription,
    pub _command_events: Subscription,
}

/// The project's worktree settings while they are edited.
pub struct ProjectEnvironmentEditor {
    pub key: ProjectActionsKey,
    pub ports: Entity<ComposerInput>,
    /// One path per line.
    pub files: Entity<ComposerInput>,
    pub error: Option<String>,
    pub saving: bool,
    pub focus_pending: bool,
}

pub struct ProjectActionsController {
    pub active: Option<ProjectActionsKey>,
    pub generation: u64,
    mutation_generation: u64,
    pub cache: HashMap<ProjectActionsKey, ProjectActionsStatus>,
    pub menu: popover::Popup<()>,
    pub menu_scroll: gpui::ScrollHandle,
    pub editor: Option<ProjectActionEditor>,
    /// Stays behind `editor` when a setup or teardown action is edited from it.
    pub environment: Option<ProjectEnvironmentEditor>,
    pub request_task: Option<Task<()>>,
    pub mutation_task: Option<Task<()>>,
}

impl Default for ProjectActionsController {
    fn default() -> Self {
        Self {
            active: None,
            generation: 0,
            mutation_generation: 0,
            cache: HashMap::new(),
            menu: popover::Popup::default(),
            menu_scroll: gpui::ScrollHandle::new(),
            editor: None,
            environment: None,
            request_task: None,
            mutation_task: None,
        }
    }
}

impl ProjectActionsController {
    pub fn activate(&mut self, key: Option<ProjectActionsKey>) -> bool {
        if self.active == key {
            return false;
        }
        self.active = key;
        self.generation = self.generation.wrapping_add(1);
        self.menu = popover::Popup::default();
        self.menu_scroll = gpui::ScrollHandle::new();
        self.editor = None;
        self.environment = None;
        self.request_task = None;
        self.invalidate_mutation();
        true
    }

    fn invalidate_mutation(&mut self) {
        self.mutation_generation = self.mutation_generation.wrapping_add(1);
        self.mutation_task = None;
    }

    pub fn begin_mutation(&mut self) -> u64 {
        self.invalidate_mutation();
        self.mutation_generation
    }

    pub fn is_current_mutation(&self, key: &ProjectActionsKey, generation: u64) -> bool {
        self.active.as_ref() == Some(key) && self.mutation_generation == generation
    }

    pub fn active_status(&self) -> Option<&ProjectActionsStatus> {
        self.active.as_ref().and_then(|key| self.cache.get(key))
    }

    pub fn active_snapshot(&self) -> Option<&ProjectActionsSnapshot> {
        self.active_status()
            .and_then(ProjectActionsStatus::snapshot)
    }

    /// Keep a surface for the active project while its first request is pending
    /// or has failed, without borrowing another project's cached actions.
    pub fn visible_snapshot(&self) -> Option<ProjectActionsSnapshot> {
        let key = self.active.as_ref()?;
        match self.active_status()? {
            ProjectActionsStatus::Ready(snapshot)
            | ProjectActionsStatus::Saving(snapshot)
            | ProjectActionsStatus::Unavailable {
                snapshot: Some(snapshot),
                ..
            } => Some(snapshot.clone()),
            ProjectActionsStatus::Idle
            | ProjectActionsStatus::Loading
            | ProjectActionsStatus::Unavailable { snapshot: None, .. } => {
                Some(ProjectActionsSnapshot {
                    space_id: key.space_id.clone(),
                    actions: Vec::new(),
                    importable_actions: Vec::new(),
                    project_file_issue: None,
                    environment: None,
                })
            }
            ProjectActionsStatus::Unsupported => None,
        }
    }

    pub fn begin_load(&mut self, key: &ProjectActionsKey) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        // Revalidation must not flash a loading control for a host already
        // known not to support actions.
        if !matches!(self.cache.get(key), Some(ProjectActionsStatus::Unsupported))
            && self
                .cache
                .get(key)
                .and_then(ProjectActionsStatus::snapshot)
                .is_none()
        {
            self.cache
                .insert(key.clone(), ProjectActionsStatus::Loading);
        }
        generation
    }

    pub fn accept_load(
        &mut self,
        key: &ProjectActionsKey,
        generation: u64,
        result: Result<ProjectActionsSnapshot, String>,
    ) -> bool {
        if self.active.as_ref() != Some(key) || self.generation != generation {
            return false;
        }
        let next = match result {
            Ok(snapshot) => ProjectActionsStatus::Ready(snapshot),
            Err(message) if unknown_method(&message) => ProjectActionsStatus::Unsupported,
            Err(message) => ProjectActionsStatus::Unavailable {
                snapshot: self
                    .cache
                    .get(key)
                    .and_then(|state| state.snapshot().cloned()),
                message,
            },
        };
        self.cache.insert(key.clone(), next);
        true
    }

    pub fn mark_unavailable(&mut self, key: &ProjectActionsKey, message: String) {
        let snapshot = self
            .cache
            .get(key)
            .and_then(|state| state.snapshot().cloned());
        let state = if unknown_method(&message) {
            ProjectActionsStatus::Unsupported
        } else {
            ProjectActionsStatus::Unavailable { snapshot, message }
        };
        self.cache.insert(key.clone(), state);
    }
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

pub fn action_icon(icon: ProjectActionIcon) -> &'static str {
    match icon {
        ProjectActionIcon::Play => crate::icons::ACTION_PLAY,
        ProjectActionIcon::Test => crate::icons::ACTION_TEST,
        ProjectActionIcon::Lint => crate::icons::ACTION_LINT,
        ProjectActionIcon::Configure => crate::icons::ACTION_CONFIGURE,
        ProjectActionIcon::Build => crate::icons::ACTION_BUILD,
        ProjectActionIcon::Debug => crate::icons::ACTION_DEBUG,
    }
}

pub const ACTION_ICONS: [(ProjectActionIcon, &str); 6] = [
    (ProjectActionIcon::Play, "Play"),
    (ProjectActionIcon::Test, "Test"),
    (ProjectActionIcon::Lint, "Lint"),
    (ProjectActionIcon::Configure, "Configure"),
    (ProjectActionIcon::Build, "Build"),
    (ProjectActionIcon::Debug, "Debug"),
];

pub fn draft_from_action(action: &ProjectAction) -> ProjectActionDraft {
    ProjectActionDraft {
        name: action.name.clone(),
        command: action.command.clone(),
        icon: action.icon,
        run_on_worktree_create: action.run_on_worktree_create,
        run_on_worktree_remove: action.run_on_worktree_remove,
    }
}

fn unknown_method(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    message.contains("unknown method") || message.contains("unknownmethod")
}
