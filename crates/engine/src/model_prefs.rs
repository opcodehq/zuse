//! Per-device model choices for each provider: models the user hid from the
//! pickers, and model IDs they added by hand (a new release the CLI's catalog
//! doesn't list yet, a proxy's own model names, a pinned snapshot).
//! Older models start hidden ([`zuse_protocol::model_defaults`]); the ones the
//! user turned on are remembered as `shown`.
//!
//! Stored in `{data_dir}/model-prefs.json`. Every catalog the engine serves
//! goes through [`ModelPrefs::apply`], so the composer, defaults and titles all
//! see the same list; Settings reads the unfiltered view from
//! [`ModelPrefs::entries`].

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use zuse_protocol::{HarnessId, Model, ProviderModel, ProviderModelPrefs, ReasoningLevel};

use crate::EngineError;

/// The longest model ID accepted — real IDs are short; this only keeps a
/// pasted paragraph out of every catalog.
const MAX_ID_LEN: usize = 200;

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct File {
    #[serde(default)]
    providers: BTreeMap<String, Stored>,
}

/// One provider's saved choices.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    #[serde(flatten)]
    prefs: ProviderModelPrefs,
    /// Models that start off and the user turned on.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    shown: BTreeSet<String>,
}

impl Stored {
    fn is_custom(&self, id: &str) -> bool {
        self.prefs.custom.iter().any(|m| m.id == id)
    }

    fn hides(&self, id: &str, off: &HashSet<String>) -> bool {
        self.prefs.hidden.iter().any(|h| h == id)
            || (off.contains(id) && !self.shown.contains(id) && !self.is_custom(id))
    }
}

/// The models in `models` that start off for `harness`.
fn off_by_default(harness: HarnessId, models: &[Model]) -> HashSet<String> {
    let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
    zuse_protocol::model_defaults::off_by_default(harness, &ids)
}

#[derive(Clone)]
pub struct ModelPrefs {
    path: Arc<PathBuf>,
    file: Arc<Mutex<File>>,
}

fn key(harness: HarnessId) -> String {
    serde_json::to_value(harness)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

impl ModelPrefs {
    pub fn open(data_dir: &Path) -> Self {
        let path = data_dir.join("model-prefs.json");
        let file = std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        Self {
            path: Arc::new(path),
            file: Arc::new(Mutex::new(file)),
        }
    }

    fn get(&self, harness: HarnessId) -> Stored {
        self.lock()
            .providers
            .get(&key(harness))
            .cloned()
            .unwrap_or_default()
    }

    /// Replace one provider's choices. IDs are trimmed and de-duplicated; a
    /// custom ID that is also hidden stays hidden. `prefs.hidden` is what
    /// Settings shows as off, so a model in `catalog` that starts off and is
    /// missing from it was turned on.
    pub fn set(
        &self,
        harness: HarnessId,
        prefs: ProviderModelPrefs,
        catalog: &[Model],
    ) -> Result<(), EngineError> {
        let mut prefs = normalize(prefs)?;
        let old = self.get(harness);
        let off = off_by_default(harness, catalog);
        let shown = old
            .shown
            .iter()
            .chain(off.iter().filter(|id| !old.is_custom(id)))
            .filter(|id| !prefs.hidden.contains(id))
            .filter(|id| !prefs.custom.iter().any(|m| m.id == **id))
            .cloned()
            .collect();
        // Off already by default: leave those to the default, so they come
        // back by themselves if it changes.
        prefs
            .hidden
            .retain(|id| !off.contains(id) || prefs.custom.iter().any(|m| m.id == *id));
        let next = Stored { prefs, shown };
        let mut file = self.lock().clone();
        if next == Stored::default() {
            file.providers.remove(&key(harness));
        } else {
            file.providers.insert(key(harness), next);
        }
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_vec_pretty(&file)
            .map_err(|e| EngineError::Other(format!("serialize model prefs: {e}")))?;
        let staging = self
            .path
            .with_extension(format!("{}.partial", uuid::Uuid::new_v4()));
        std::fs::write(&staging, json)?;
        std::fs::rename(&staging, self.path.as_ref()).inspect_err(|_| {
            let _ = std::fs::remove_file(&staging);
        })?;
        *self.lock() = file;
        Ok(())
    }

    /// The catalog a picker shows: hidden models removed, custom IDs appended
    /// (offering the provider's reasoning levels, since the CLI decides).
    pub fn apply(
        &self,
        harness: HarnessId,
        models: Vec<Model>,
        reasoning: &[ReasoningLevel],
    ) -> Vec<Model> {
        self.split(harness, models, reasoning).0
    }

    /// [`Self::apply`], plus the rows it left out: a chat already on one
    /// still needs its reasoning levels and options.
    pub fn split(
        &self,
        harness: HarnessId,
        mut models: Vec<Model>,
        reasoning: &[ReasoningLevel],
    ) -> (Vec<Model>, Vec<Model>) {
        let stored = self.get(harness);
        let off = off_by_default(harness, &models);
        for custom in &stored.prefs.custom {
            if !models.iter().any(|m| m.id == custom.id) {
                models.push(Model {
                    id: custom.id.clone(),
                    label: custom.label.clone().unwrap_or_else(|| custom.id.clone()),
                    description: Some("Added by you".into()),
                    reasoning_levels: reasoning.to_vec(),
                    options: Vec::new(),
                    unlimited: false,
                });
            }
        }
        let (hidden, shown): (Vec<Model>, Vec<Model>) =
            models.into_iter().partition(|m| stored.hides(&m.id, &off));
        // Never leave a provider with nothing to pick.
        if shown.is_empty() {
            (hidden, shown)
        } else {
            (shown, hidden)
        }
    }

    /// Settings' view: every model with whether it is custom or hidden.
    pub fn entries(&self, harness: HarnessId, models: &[Model]) -> Vec<ProviderModel> {
        let stored = self.get(harness);
        let off = off_by_default(harness, models);
        let mut out: Vec<ProviderModel> = models
            .iter()
            .map(|m| ProviderModel {
                id: m.id.clone(),
                label: m.label.clone(),
                description: m.description.clone(),
                custom: false,
                hidden: stored.hides(&m.id, &off),
            })
            .collect();
        for custom in &stored.prefs.custom {
            match out.iter_mut().find(|m| m.id == custom.id) {
                // The CLI caught up and lists it now; keep it removable.
                Some(existing) => existing.custom = true,
                None => out.push(ProviderModel {
                    id: custom.id.clone(),
                    label: custom.label.clone().unwrap_or_else(|| custom.id.clone()),
                    description: None,
                    custom: true,
                    hidden: stored.hides(&custom.id, &off),
                }),
            }
        }
        out
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, File> {
        self.file.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn normalize(mut prefs: ProviderModelPrefs) -> Result<ProviderModelPrefs, EngineError> {
    let mut seen = std::collections::HashSet::new();
    let mut custom = Vec::new();
    for mut model in prefs.custom {
        model.id = model.id.trim().to_owned();
        model.label = model
            .label
            .map(|l| l.trim().to_owned())
            .filter(|l| !l.is_empty());
        if model.id.is_empty() {
            continue;
        }
        if model.id.len() > MAX_ID_LEN || model.id.chars().any(char::is_whitespace) {
            return Err(EngineError::Other(format!(
                "“{}” isn't a model ID — IDs have no spaces.",
                model.id
            )));
        }
        if seen.insert(model.id.clone()) {
            custom.push(model);
        }
    }
    prefs.custom = custom;
    prefs.hidden = prefs
        .hidden
        .into_iter()
        .map(|id| id.trim().to_owned())
        .filter(|id| !id.is_empty())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    Ok(prefs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn models(ids: &[&str]) -> Vec<Model> {
        ids.iter()
            .map(|id| Model {
                id: (*id).into(),
                label: (*id).into(),
                description: None,
                reasoning_levels: vec![ReasoningLevel::High],
                options: vec![],
                unlimited: false,
            })
            .collect()
    }
    fn ids(models: &[Model]) -> Vec<&str> {
        models.iter().map(|m| m.id.as_str()).collect()
    }
    /// What Settings sends: every row it shows as off, after `flip`.
    fn toggle(prefs: &ModelPrefs, catalog: &[Model], flip: &str) {
        let hidden = prefs
            .entries(HarnessId::ClaudeCode, catalog)
            .into_iter()
            .filter(|m| m.hidden != (m.id == flip))
            .map(|m| m.id)
            .collect();
        let next = ProviderModelPrefs {
            hidden,
            custom: vec![],
        };
        prefs.set(HarnessId::ClaudeCode, next, catalog).unwrap();
    }

    #[test]
    fn an_old_model_starts_off_and_its_toggle_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let prefs = ModelPrefs::open(dir.path());
        let catalog = models(&["claude-fable-5-2", "claude-opus-5-6", "claude-opus-4-8"]);
        let (shown, hidden) = prefs.split(HarnessId::ClaudeCode, catalog.clone(), &[]);
        assert_eq!(ids(&shown), ["claude-fable-5-2", "claude-opus-5-6"]);
        assert_eq!(ids(&hidden), ["claude-opus-4-8"]);
        assert_eq!(hidden[0].reasoning_levels, [ReasoningLevel::High]);

        toggle(&prefs, &catalog, "claude-opus-4-8");
        toggle(&prefs, &catalog, "claude-opus-5-6");
        let prefs = ModelPrefs::open(dir.path());
        let shown = prefs.apply(HarnessId::ClaudeCode, catalog.clone(), &[]);
        assert_eq!(ids(&shown), ["claude-fable-5-2", "claude-opus-4-8"]);

        // Off again, and a catalog that failed to load forgets nothing.
        toggle(&prefs, &catalog, "claude-opus-5-6");
        prefs
            .set(HarnessId::ClaudeCode, Default::default(), &[])
            .unwrap();
        assert_eq!(
            prefs
                .apply(HarnessId::ClaudeCode, catalog.clone(), &[])
                .len(),
            3
        );
        toggle(&prefs, &catalog, "claude-opus-4-8");
        let shown = prefs.apply(HarnessId::ClaudeCode, catalog, &[]);
        assert_eq!(ids(&shown), ["claude-fable-5-2", "claude-opus-5-6"]);
        assert_eq!(prefs.get(HarnessId::ClaudeCode), Stored::default());
    }

    #[test]
    fn choices_saved_before_defaults_existed_still_load_and_added_models_stay_on() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("model-prefs.json"),
            r#"{"providers":{"claude-code":{"hidden":["claude-opus-5-6"],"custom":[{"id":"claude-opus-4-8"}]}}}"#,
        )
        .unwrap();
        let prefs = ModelPrefs::open(dir.path());
        let catalog = models(&["claude-fable-5-2", "claude-opus-5-6", "claude-opus-4-8"]);
        let shown = prefs.apply(HarnessId::ClaudeCode, catalog, &[]);
        assert_eq!(ids(&shown), ["claude-fable-5-2", "claude-opus-4-8"]);
    }
}
