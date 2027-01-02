//! Client presentation state shared without filesystem or rendering dependencies.
mod cloud_projects;
mod effort;
pub use cloud_projects::{
    CloudProjectGroup, ProjectLabelInput, cloud_project_group, cloud_project_short_name,
    project_labels, repository_checkout, repository_key, repository_labels,
    repository_owner_and_name,
};
pub mod git_history;
pub mod image_note;
pub mod intern_files;
pub mod intern_mascots;
pub mod intern_panel;
pub mod intern_templates;
pub mod intern_threads;
mod model_config;
pub mod motion;
pub mod words;
pub use model_config::RememberedModelConfig;
mod queue;
pub use effort::{EffortSetting, EffortStop, ModelEffort, model_effort, model_effort_option};
pub use queue::{
    QueueAction, QueueEditLease, QueuePrimaryAction, QueueRowDetails, chat_request,
    queue_edit_lease, queue_edit_review_matches, queue_primary_action, queue_row_details,
};

/// Where people who do not have Zuse yet can get it.
pub const WEBSITE: &str = "https://www.zuse.sh";

use crate::Model;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SidebarView {
    Threads,
    #[default]
    Projects,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelSelection {
    pub provider: String,
    pub model: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AppearanceMode {
    #[default]
    System,
    Light,
    Dark,
}
impl AppearanceMode {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }
}

/// Permission postures a new conversation can start with. The order is the
/// order the settings select lists them in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PermissionMode {
    #[default]
    ApprovalRequired,
    /// "Approve for me": the agent's automatic approver decides.
    Auto,
    FullAccess,
}
impl PermissionMode {
    pub const ALL: [Self; 3] = [Self::ApprovalRequired, Self::Auto, Self::FullAccess];
    /// Convert a composer access selection into its persisted new-chat default.
    pub fn from_sandbox(level: crate::SandboxLevel) -> Self {
        match level {
            crate::SandboxLevel::WorkspaceWrite => Self::ApprovalRequired,
            crate::SandboxLevel::Auto => Self::Auto,
            crate::SandboxLevel::DangerFullAccess => Self::FullAccess,
        }
    }
    pub fn label(self) -> &'static str {
        access_details(self.sandbox()).label
    }
    pub fn sandbox(self) -> crate::SandboxLevel {
        match self {
            Self::ApprovalRequired => crate::SandboxLevel::WorkspaceWrite,
            Self::Auto => crate::SandboxLevel::Auto,
            Self::FullAccess => crate::SandboxLevel::DangerFullAccess,
        }
    }
    /// Defaults apply only before a conversation exists. An existing chat
    /// without stored configuration keeps the conservative legacy posture.
    pub fn for_chat(self, chat: Option<&crate::Chat>) -> crate::SandboxLevel {
        match chat {
            Some(chat) => chat
                .config
                .as_ref()
                .map(|config| config.sandbox)
                .unwrap_or_default(),
            None => self.sandbox(),
        }
    }
}

/// Shared composer labels and Hugeicons identities for actual run postures.
pub struct AccessDetails {
    pub label: &'static str,
    pub description: &'static str,
    pub icon: &'static str,
}
/// The composer's access menu order. Plan mode is a separate toggle.
pub const ACCESS_LEVELS: [crate::SandboxLevel; 3] = [
    crate::SandboxLevel::WorkspaceWrite,
    crate::SandboxLevel::Auto,
    crate::SandboxLevel::DangerFullAccess,
];
/// Descriptions stay one short line so the menu never wraps.
pub fn access_details(level: crate::SandboxLevel) -> AccessDetails {
    match level {
        crate::SandboxLevel::WorkspaceWrite => AccessDetails {
            label: "Ask for approval",
            description: "Asks before restricted actions.",
            icon: "icons/access-ask.svg",
        },
        crate::SandboxLevel::Auto => AccessDetails {
            label: "Approve for me",
            description: "Reviews actions, asks when needed.",
            icon: "icons/access-auto.svg",
        },
        crate::SandboxLevel::DangerFullAccess => AccessDetails {
            label: "Full access",
            description: "Runs actions without approval.",
            icon: "icons/access-full.svg",
        },
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DefaultModelSelection {
    pub provider: crate::HarnessId,
    pub model: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub model_options: serde_json::Map<String, serde_json::Value>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkspaceMode {
    #[default]
    Worktree,
    Local,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WorkspacePreferences {
    pub keyboard_shortcuts: Vec<crate::keybindings::Rule>,
    pub display_name: String,
    pub sidebar_width: Option<u16>,
    pub sidebar_view: SidebarView,
    pub appearance: AppearanceMode,
    pub reduce_motion: motion::ReduceMotion,
    pub pause_animations_in_background: bool,
    pub completion_sound: crate::completion_sound::CompletionSoundPreferences,
    pub provider_update_notifications: bool,
    pub default_permission_mode: PermissionMode,
    pub collapsed_projects: Vec<String>,
    pub workspace_by_project: BTreeMap<String, WorkspaceMode>,
    pub default_provider: Option<String>,
    pub cloud_provider: Option<String>,
    pub cloud_sizes: BTreeMap<String, String>,
    pub default_models: BTreeMap<String, String>,
    pub recent_models: Vec<ModelSelection>,
    pub model_config_history: Vec<RememberedModelConfig>,
}
impl WorkspacePreferences {
    pub fn starting_model(&self) -> Option<(String, Option<String>)> {
        if let Some(provider) = &self.default_provider {
            return Some((provider.clone(), self.default_models.get(provider).cloned()));
        }
        if let Some(config) = self.model_config_history.first() {
            return Some((config.provider.clone(), config.model.clone()));
        }
        self.recent_models
            .first()
            .map(|choice| (choice.provider.clone(), Some(choice.model.clone())))
    }

    pub fn model_config(
        &self,
        provider: &str,
        model: Option<&str>,
    ) -> Option<&RememberedModelConfig> {
        self.model_config_history
            .iter()
            .find(|entry| entry.provider == provider && entry.model.as_deref() == model)
    }
    pub fn remember_model_config(&mut self, config: RememberedModelConfig) {
        self.model_config_history
            .retain(|entry| entry.provider != config.provider || entry.model != config.model);
        self.model_config_history.insert(0, config);
        model_config::normalize_history(&mut self.model_config_history);
    }

    pub fn record_model(&mut self, selection: ModelSelection) {
        self.recent_models.retain(|old| old != &selection);
        self.recent_models.insert(0, selection);
        self.recent_models.truncate(8);
    }
    pub fn set_default(&mut self, selection: ModelSelection) {
        self.default_provider = Some(selection.provider.clone());
        self.default_models
            .insert(selection.provider.clone(), selection.model.clone());
        self.record_model(selection);
    }
    pub fn normalize(&mut self) {
        self.sidebar_width = self.sidebar_width.map(|width| width.clamp(200, 300));
        let provider = |id: &str| {
            crate::cloud_computers::ProviderId::ALL
                .iter()
                .any(|p| p.as_str() == id)
        };
        if self
            .cloud_provider
            .as_deref()
            .is_some_and(|id| !provider(id))
        {
            self.cloud_provider = None;
        }
        self.cloud_sizes.retain(|id, size| {
            provider(id)
                && !size.is_empty()
                && size.len() <= 64
                && size
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        });
        self.recent_models.truncate(8);
        model_config::normalize_history(&mut self.model_config_history);
        self.collapsed_projects.truncate(512);
        self.default_models
            .retain(|provider, model| provider.len() <= 128 && model.len() <= 1024);
    }
}

#[derive(Default)]
pub struct ProviderCatalog {
    pub models: Vec<Model>,
    pub error: Option<String>,
    pub request: Option<u64>,
    pub loaded: bool,
    pub stale: bool,
}
#[derive(Default)]
pub struct PickerCatalog {
    pub providers: BTreeMap<String, ProviderCatalog>,
    requests: BTreeMap<u64, String>,
}
impl PickerCatalog {
    pub fn begin(&mut self, provider: &str, request: u64) {
        let catalog = self.providers.entry(provider.to_owned()).or_default();
        if let Some(old) = catalog.request.replace(request) {
            self.requests.remove(&old);
        }
        catalog.error = None;
        self.requests.insert(request, provider.to_owned());
    }
    pub fn complete(&mut self, request: u64, result: Result<Vec<Model>, String>) -> bool {
        let Some(provider) = self.requests.remove(&request) else {
            return false;
        };
        let catalog = self.providers.get_mut(&provider).unwrap();
        if catalog.request != Some(request) {
            return false;
        }
        catalog.request = None;
        catalog.stale = false;
        match result {
            Ok(models) => {
                catalog.models = models;
                catalog.error = None;
                catalog.loaded = true;
            }
            Err(error) => catalog.error = Some(error),
        }
        true
    }
    pub fn contains_request(&self, id: u64) -> bool {
        self.requests.contains_key(&id)
    }
    pub fn retire(&mut self) -> Vec<u64> {
        let ids = self.requests.keys().copied().collect();
        *self = Self::default();
        ids
    }
    pub fn interrupted(&mut self) {
        self.requests.clear();
        for catalog in self.providers.values_mut() {
            catalog.stale = true;
            if catalog.request.take().is_some() {
                catalog.error =
                    Some("Connection interrupted. Refresh to check available models.".into());
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectIdentity {
    pub key: String,
    pub path: String,
    pub name: String,
}
pub fn project_identity(
    cwd: Option<&str>,
    space_id: Option<&str>,
    spaces: &[crate::Space],
    roots: &[&str],
) -> ProjectIdentity {
    if crate::projectless::is_projectless_cwd(cwd) {
        return ProjectIdentity {
            key: String::new(),
            path: String::new(),
            name: "No project".into(),
        };
    }
    if let Some(space) = space_id.and_then(|id| spaces.iter().find(|s| s.id == id)) {
        let representative = crate::view::representative_space(spaces, space);
        return ProjectIdentity {
            key: crate::view::project_key(space),
            path: representative.path.clone(),
            name: representative.display_name().to_owned(),
        };
    }
    let path = project_root(cwd, roots.iter().copied())
        .unwrap_or_default()
        .to_owned();
    let name = path
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(&path)
        .to_owned();
    ProjectIdentity {
        key: format!("folder:{path}"),
        path,
        name,
    }
}

/// A nested folder belongs to the longest matching repository root. Scratch
/// conversations remain projectless; basename collisions never merge projects.
pub fn project_root<'a>(
    cwd: Option<&'a str>,
    roots: impl IntoIterator<Item = &'a str>,
) -> Option<&'a str> {
    let cwd = cwd?.trim_end_matches('/');
    if crate::projectless::is_projectless_cwd(Some(cwd)) {
        return None;
    }
    roots
        .into_iter()
        .filter(|root| {
            let root = root.trim_end_matches('/');
            cwd == root
                || cwd
                    .strip_prefix(root)
                    .is_some_and(|rest| rest.starts_with('/'))
        })
        .max_by_key(|root| root.len())
        .or(Some(cwd))
}

/// Switches represent boolean speed settings and binary context sizes;
/// two arbitrary model names remain a choice menu.
pub fn model_option_switch_values<'a>(
    id: &str,
    choices: impl IntoIterator<Item = &'a str>,
) -> Option<(&'a str, &'a str)> {
    let mut choices = choices.into_iter();
    let values = [choices.next()?, choices.next()?];
    if choices.next().is_some() {
        return None;
    }
    let has = |value: &str| {
        values
            .iter()
            .any(|choice| choice.eq_ignore_ascii_case(value))
    };
    let boolean = (has("on") && has("off")) || (has("true") && has("false"));
    if !boolean && !has("fast") && !id.to_ascii_lowercase().contains("context") {
        return None;
    }
    binary_switch_values(values)
}

/// Canonical enabled/disabled identities for a binary model option. Stored
/// defaults may themselves be enabled; they do not determine switch position.
pub fn binary_switch_values<'a>(
    choices: impl IntoIterator<Item = &'a str>,
) -> Option<(&'a str, &'a str)> {
    let mut choices = choices.into_iter();
    let first = choices.next()?;
    let second = choices.next()?;
    if choices.next().is_some() {
        return None;
    }
    let enabled = |value: &str| {
        ["on", "true", "fast"]
            .iter()
            .any(|on| value.eq_ignore_ascii_case(on))
    };
    let context_size = |value: &str| {
        let value = value.to_ascii_lowercase();
        let (number, scale) = if let Some(value) = value.strip_suffix('m') {
            (value, 1_000_000.)
        } else if let Some(value) = value.strip_suffix('k') {
            (value, 1_000.)
        } else {
            return None;
        };
        number.parse::<f64>().ok().map(|number| number * scale)
    };
    if enabled(first)
        || (!enabled(second)
            && context_size(first)
                .zip(context_size(second))
                .is_some_and(|(first, second)| first > second))
    {
        Some((first, second))
    } else {
        Some((second, first))
    }
}

#[cfg(test)]
mod permission_tests {
    use super::*;
    use crate::SandboxLevel;
    #[test]
    fn new_defaults_never_rewrite_existing_or_legacy_chat_permissions() {
        let mut chat: crate::Chat = serde_json::from_value(serde_json::json!({"id":"c","deviceId":"d","archived":false,"createdAt":"2026-01-01T00:00:00Z","config":{"harness":"codex","sandbox":"read-only"}})).unwrap();
        assert_eq!(
            PermissionMode::FullAccess.for_chat(Some(&chat)),
            SandboxLevel::WorkspaceWrite
        );
        chat.config.as_mut().unwrap().sandbox = SandboxLevel::Auto;
        assert_eq!(
            PermissionMode::FullAccess.for_chat(Some(&chat)),
            SandboxLevel::Auto
        );
        chat.config = None;
        assert_eq!(
            PermissionMode::FullAccess.for_chat(Some(&chat)),
            SandboxLevel::WorkspaceWrite
        );
        assert_eq!(
            PermissionMode::FullAccess.for_chat(None),
            SandboxLevel::DangerFullAccess
        );
        assert_eq!(
            PermissionMode::ApprovalRequired.for_chat(None),
            SandboxLevel::WorkspaceWrite
        );
        let preferences: WorkspacePreferences =
            serde_json::from_value(serde_json::json!({"sidebarView":"projects"})).unwrap();
        assert_eq!(
            preferences.default_permission_mode,
            PermissionMode::ApprovalRequired
        );
    }
}

/// A readable account label without exposing the full mailbox in the UI.
pub fn masked_email(email: &str) -> String {
    match email.split_once('@') {
        Some((local, domain)) => format!("{}•••@{domain}", local.chars().next().unwrap_or('•')),
        None => "•••".to_owned(),
    }
}

pub mod intern_message;
