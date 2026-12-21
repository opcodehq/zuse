//! Sticky composer defaults — the new-chat "remember my last picks" store
//! (zuse parity: localStorage `zuse.composer.defaults:v1`, defaults.ts).
//!
//! A small JSON file beside `ui-settings.json` (that file is the shell's and
//! is saved debounced from its own boot-time copy, so the composer keeps its
//! own file rather than racing it): last harness, last model per harness
//! (id + label, so the chip names the pick before the model list loads),
//! last reasoning level, and last model option picks per harness. Written
//! synchronously on every pick (picks are rare); corrupt or missing files fall
//! back to defaults.

use std::collections::HashMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use zuse_protocol::{HarnessId, ReasoningLevel};

const FILE_NAME: &str = "composer-defaults.json";

/// Model option picks: option id → choice id (the `ChatConfig` shape).
pub type ModelOptions = serde_json::Map<String, serde_json::Value>;

/// Remembered model per harness — id plus display label, mirroring zuse's
/// `modelByHarness` storing the full `Model` object "so the pill never flashes
/// a raw id or 'Default'".
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RememberedModel {
    pub id: String,
    pub label: String,
}

/// One starred model in the picker (keyed `provider:model`) — harness + model id, insertion-ordered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FavoriteModel {
    pub harness: HarnessId,
    pub model: String,
}

/// The destination a new chat reopens on: a computer (this one or a remote
/// one, with Local or Worktree remembered per project) or Cloud on a
/// connected repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum NewChatDestination {
    Computer,
    Cloud {
        #[serde(rename = "projectId")]
        project_id: String,
        #[serde(rename = "accountId")]
        account_id: String,
    },
}

impl NewChatDestination {
    /// Cloud on `row` (a cloud project row), when it names its repository.
    pub fn cloud(row: &serde_json::Value) -> Option<Self> {
        Some(Self::Cloud {
            project_id: row["projectId"].as_str()?.to_owned(),
            account_id: row["accountId"].as_str()?.to_owned(),
        })
    }

    /// Whether this is Cloud on `row`'s repository.
    pub fn is_cloud_on(&self, row: &serde_json::Value) -> bool {
        matches!(self, Self::Cloud { project_id, account_id }
            if row["projectId"].as_str() == Some(project_id)
                && row["accountId"].as_str() == Some(account_id))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ComposerDefaults {
    /// Last harness picked on the new-chat canvas.
    pub harness: Option<HarnessId>,
    pub connection: Option<String>,
    /// Last model picked, per harness (restored on harness switch).
    pub model_by_harness: HashMap<HarnessId, RememberedModel>,
    /// Last saved account picked, per harness (restored on new chats).
    pub account_by_harness: HashMap<HarnessId, String>,
    /// Last reasoning level picked (global, like zuse's `reasoning` key).
    /// The fallback for models with no level of their own yet.
    pub reasoning: Option<ReasoningLevel>,
    /// Last reasoning level picked per harness and model id, so switching
    /// back to a model (or its provider) restores the effort it was run at.
    pub reasoning_by_model: HashMap<HarnessId, HashMap<String, ReasoningLevel>>,
    /// Last non-default model option picks (option id → choice id), per
    /// harness and model id. Model-scoped because each pick was validated
    /// against that model's catalog row, so it stays safe to send before the
    /// catalog reloads (the Claude harness appends `[1m]` to any model id).
    pub model_options_by_model: HashMap<HarnessId, HashMap<String, ModelOptions>>,
    /// Every readable model label ever seen (id → label), fed from local
    /// and cloud catalog loads. It is the on-disk copy of
    /// [`zuse_protocol::model_names`]' memory, so names survive a restart.
    pub model_labels: HashMap<String, String>,
    /// Last device picked for new sessions (the composer's device selector).
    pub device: Option<String>,
    /// Last project picked for new sessions; `None` + `no_project` = the
    /// remembered "Don't work in a project" state.
    pub project: Option<String>,
    /// Remembered "Don't work in a project" opt-out.
    pub no_project: bool,
    /// Where the last new chat was headed, as the user picked it. `None`
    /// until the first pick: only then may a new chat choose Cloud by itself.
    pub destination: Option<NewChatDestination>,
    /// New-chat workspace mode, remembered independently for each project.
    pub workspace_by_project: HashMap<String, zuse_protocol::presentation::WorkspaceMode>,
    /// Starred models (the picker's favorites rail), in starring order.
    pub favorites: Vec<FavoriteModel>,
    /// The computer (device id) last used for each project, by repository
    /// identity: the default for that project's next new chat.
    pub computer_by_project: HashMap<String, String>,
    #[serde(skip)]
    pub(crate) stale: bool,
}

impl ComposerDefaults {
    /// Load from `{data_dir}/composer-defaults.json`; defaults on any failure.
    pub fn load(data_dir: &Path) -> Self {
        match std::fs::read_to_string(Self::path(data_dir)) {
            Ok(text) => match serde_json::from_str::<ComposerDefaults>(&text) {
                Ok(defaults) => defaults.teach_labels(),
                Err(err) => {
                    tracing::warn!(error = %err, "composer-defaults corrupt; using defaults");
                    Self::default()
                }
            },
            Err(err) => Self {
                stale: err.kind() != io::ErrorKind::NotFound,
                ..Self::default()
            },
        }
    }

    pub fn read(data_dir: &Path) -> io::Result<Self> {
        match std::fs::read_to_string(Self::path(data_dir)) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            text => serde_json::from_str(&text?)
                .map(Self::teach_labels)
                .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err)),
        }
    }

    pub fn reload(&mut self, data_dir: &Path) -> io::Result<()> {
        *self = Self::read(data_dir).inspect_err(|err| {
            self.stale = err.kind() != io::ErrorKind::InvalidData;
        })?;
        Ok(())
    }

    /// Write atomically (temp file + rename) so a crash mid-write never corrupts.
    pub fn save(&self, data_dir: &Path) -> io::Result<()> {
        if self.stale {
            return Err(io::Error::other("composer defaults couldn't be read"));
        }
        std::fs::create_dir_all(data_dir)?;
        let path = Self::path(data_dir);
        if let Err(err) = std::fs::read(&path)
            && err.kind() != io::ErrorKind::NotFound
        {
            return Err(err);
        }
        // Each writer owns its temporary file; overlapping windows must not
        // truncate or rename one another's in-progress writes.
        let tmp = path.with_extension(format!("json.{}.tmp", uuid::Uuid::new_v4()));
        let json = serde_json::to_vec_pretty(self)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let result = (|| {
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp)?;
            file.write_all(&json)?;
            std::fs::rename(&tmp, &path)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result
    }

    pub fn path(data_dir: &Path) -> PathBuf {
        data_dir.join(FILE_NAME)
    }

    /// The remembered model for a harness, if any.
    pub fn model_for(&self, harness: HarnessId) -> Option<&RememberedModel> {
        self.model_by_harness.get(&harness)
    }

    /// The remembered account id for a harness, if any.
    pub fn account_for(&self, harness: HarnessId) -> Option<&str> {
        self.account_by_harness.get(&harness).map(String::as_str)
    }

    /// Remember an account pick for a harness on new chats.
    pub fn remember_account(&mut self, harness: HarnessId, id: String) {
        self.account_by_harness.insert(harness, id);
    }

    /// Remember a pick (zuse `saveDefaults({ harness, modelByHarness })`).
    pub fn remember_model(&mut self, harness: HarnessId, id: String, label: String) {
        self.remember_harness(harness);
        self.model_by_harness
            .insert(harness, RememberedModel { id, label });
    }

    pub fn remember_harness(&mut self, harness: HarnessId) {
        self.harness = Some(harness);
        self.connection = (harness == HarnessId::ClaudeCode)
            .then(|| zuse_providers::claude::DIRECT_CONNECTION.into());
    }

    pub fn adopt_claude_proxy(&mut self) {
        fn carry<T: Clone>(memory: &mut HashMap<HarnessId, T>) {
            if let Some(claude) = memory.get(&HarnessId::ClaudeCode).cloned() {
                memory.entry(HarnessId::ClaudeProxy).or_insert(claude);
            }
        }
        if self.connection.is_none() && matches!(self.harness, None | Some(HarnessId::ClaudeCode)) {
            self.harness = Some(HarnessId::ClaudeProxy);
        }
        carry(&mut self.model_by_harness);
        carry(&mut self.reasoning_by_model);
        carry(&mut self.model_options_by_model);
        let proxy = self.model_options_by_model.entry(HarnessId::ClaudeProxy);
        for options in proxy.or_default().values_mut() {
            options.remove(zuse_protocol::AGENT_ACCOUNT_OPTION);
        }
    }

    /// The remembered option picks for one model, if any.
    pub fn model_options_for(&self, harness: HarnessId, model: &str) -> Option<&ModelOptions> {
        self.model_options_by_model.get(&harness)?.get(model)
    }

    /// Mutable option picks for one model, created empty on first use.
    pub fn model_options_mut(&mut self, harness: HarnessId, model: &str) -> &mut ModelOptions {
        self.model_options_by_model
            .entry(harness)
            .or_default()
            .entry(model.to_string())
            .or_default()
    }

    /// The remembered reasoning level for one model, else the global one.
    pub fn reasoning_for(&self, harness: HarnessId, model: Option<&str>) -> Option<ReasoningLevel> {
        model
            .and_then(|model| self.reasoning_by_model.get(&harness)?.get(model).copied())
            .or(self.reasoning)
    }

    /// Remember a reasoning pick for one model (and as the global fallback).
    pub fn remember_reasoning(
        &mut self,
        harness: HarnessId,
        model: Option<&str>,
        level: ReasoningLevel,
    ) {
        self.reasoning = Some(level);
        if let Some(model) = model {
            self.reasoning_by_model
                .entry(harness)
                .or_default()
                .insert(model.to_string(), level);
        }
    }

    /// Names saved by earlier runs answer [`zuse_protocol::model_names`]
    /// before any catalog of this run arrives.
    fn teach_labels(self) -> Self {
        for (id, label) in &self.model_labels {
            zuse_protocol::model_names::remember(id, label);
        }
        self
    }

    /// Move what is remembered under other names for a model to its
    /// catalog id. `resolve` names the row an id stands for, if any.
    pub fn adopt_model_ids(
        &mut self,
        harness: HarnessId,
        resolve: impl Fn(&str) -> Option<String>,
    ) {
        fn rekey<T>(
            memory: Option<&mut HashMap<String, T>>,
            resolve: impl Fn(&str) -> Option<String>,
        ) {
            let Some(memory) = memory else { return };
            let renamed: Vec<_> = memory
                .keys()
                .filter_map(|id| Some((id.clone(), resolve(id).filter(|to| to != id)?)))
                .collect();
            for (from, to) in renamed {
                if let Some(value) = memory.remove(&from) {
                    // What was picked under the catalog id is newer.
                    memory.entry(to).or_insert(value);
                }
            }
        }
        rekey(self.reasoning_by_model.get_mut(&harness), &resolve);
        rekey(self.model_options_by_model.get_mut(&harness), &resolve);
        for favorite in &mut self.favorites {
            if favorite.harness == harness
                && let Some(id) = resolve(&favorite.model)
            {
                favorite.model = id;
            }
        }
        let mut seen = std::collections::HashSet::new();
        self.favorites
            .retain(|f| seen.insert((f.harness, f.model.clone())));
    }

    /// Whether a model is starred.
    pub fn is_favorite(&self, harness: HarnessId, model: &str) -> bool {
        self.favorites
            .iter()
            .any(|f| f.harness == harness && f.model == model)
    }

    /// Star/unstar a model; returns whether it is starred AFTER the toggle.
    pub fn toggle_favorite(&mut self, harness: HarnessId, model: &str) -> bool {
        if let Some(at) = self
            .favorites
            .iter()
            .position(|f| f.harness == harness && f.model == model)
        {
            self.favorites.remove(at);
            false
        } else {
            self.favorites.push(FavoriteModel {
                harness,
                model: model.to_string(),
            });
            true
        }
    }

    /// Merge a loaded catalog into the label cache. Returns whether anything
    /// changed (callers only save when it did).
    pub fn remember_labels<'a>(
        &mut self,
        models: impl Iterator<Item = (&'a str, &'a str)>,
    ) -> bool {
        let mut changed = false;
        for (id, label) in models {
            zuse_protocol::model_names::remember(id, label);
            if label.trim().is_empty() || label == id {
                continue;
            }
            if self.model_labels.get(id).map(String::as_str) != Some(label) {
                self.model_labels.insert(id.to_string(), label.to_string());
                changed = true;
            }
        }
        changed
    }
}
