//! Launch choices supplied by the cloud runtime, independent of local installations.
use crate::{HarnessId, Model};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAgentCatalog {
    /// An agent a newer peer added is left out, never the whole catalog.
    #[serde(deserialize_with = "crate::skew::known_items")]
    pub providers: Vec<CloudAgentModels>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAgentModels {
    pub id: HarnessId,
    pub name: String,
    pub default_model: String,
    #[serde(deserialize_with = "crate::skew::known_items")]
    pub models: Vec<Model>,
}

pub const MANAGED_INFERENCE_CAPABILITY: &str = "rust-managed-inference-v1";
/// Stream error code when the credits provider refused payment for a
/// request (upstream 402). No generation ran and nothing was charged.
pub const INFERENCE_PAYMENT_REQUIRED: &str = "inference_upstream_payment_required";
/// What a chat shows for [`INFERENCE_PAYMENT_REQUIRED`]: never the
/// provider's billing details.
pub const CREDITS_UNAVAILABLE_MESSAGE: &str =
    "Zuse credits are temporarily unavailable. Try again shortly.";

pub fn is_managed_inference(agent: &str, model: &str) -> bool {
    agent == "zuse" && crate::cloud_launch::is_credit_model(model)
}

impl CloudAgentModels {
    /// Keep certified labels and defaults; append newly discovered choices.
    pub fn merge_live(&mut self, models: Vec<Model>) -> bool {
        let before = self.models.len();
        for mut model in models {
            if valid_model_id(&model.id) && !self.models.iter().any(|m| m.id == model.id) {
                model.description = Some("New".into());
                self.models.push(model);
            }
        }
        self.models.len() != before
    }
    /// Add what discovery found for this agent. An agent that lists its own
    /// models ([`advertises_own_models`]) gets exactly that list, in its order
    /// and with its labels and levels, as the local picker shows it; models it
    /// no longer advertises stay after it, unchanged, so a computer holding
    /// them keeps accepting the catalog ([`CatalogUpdate::extends`]). Every
    /// other agent goes through [`Self::merge_live`]. Whether anything changed.
    pub fn merge_discovered(&mut self, models: Vec<Model>) -> bool {
        if !advertises_own_models(self.id) {
            return self.merge_live(models);
        }
        let before = self.models.clone();
        let mut previous = std::mem::take(&mut self.models);
        for model in models.into_iter().filter(|m| valid_model_id(&m.id)) {
            if self.models.iter().any(|m| m.id == model.id) {
                continue;
            }
            match previous.iter().position(|m| m.id == model.id) {
                Some(index) => self.models.push(previous.remove(index)),
                None => self.models.push(model),
            }
        }
        self.models.append(&mut previous);
        self.models != before
    }
    pub fn has_models_and_valid_default(&self) -> bool {
        !self.models.is_empty()
            && (self.resolve_model(&self.default_model).is_some()
                || (self.default_model.is_empty()
                    && self.id == HarnessId::Zuse
                    && self
                        .models
                        .iter()
                        .all(|model| is_managed_inference("zuse", &model.id))))
    }

    /// A default the server may replace: empty, or not among the models.
    /// The server repairs such catalogs (see `installed_catalogs`); a computer
    /// still holding the old one must accept the repair, or it refuses every
    /// message from then on.
    fn default_needs_repair(&self) -> bool {
        self.default_model.is_empty() || self.resolve_model(&self.default_model).is_none()
    }

    pub fn resolve_model(&self, id: &str) -> Option<&Model> {
        resolve_model(self.id, &self.models, id)
    }
}

/// The catalog row for a model id. Claude Code also accepts bare family
/// aliases, which older chats and favorites still carry: those name the
/// family's first row.
pub fn resolve_model<'a>(harness: HarnessId, models: &'a [Model], id: &str) -> Option<&'a Model> {
    models.iter().find(|model| model.id == id).or_else(|| {
        let family = match (harness, id) {
            (HarnessId::ClaudeCode | HarnessId::ClaudeProxy, "sonnet") => "claude-sonnet-",
            (HarnessId::ClaudeCode | HarnessId::ClaudeProxy, "opus") => "claude-opus-",
            (HarnessId::ClaudeCode | HarnessId::ClaudeProxy, "haiku") => "claude-haiku-",
            (HarnessId::ClaudeCode | HarnessId::ClaudeProxy, "fable") => "claude-fable-",
            _ => return None,
        };
        models.iter().find(|model| model.id.starts_with(family))
    })
}

/// The execution harness is native, while the grant remains provider-scoped.
pub const NATIVE_MODELS_CAPABILITY: &str = "rust-native-models-v1";
pub fn native_provider(model: &str) -> Option<&'static str> {
    let (provider, id) = model.split_once('/')?;
    if !valid_model_id(id) {
        return None;
    }
    match provider {
        "chatgpt" => Some("codex"),
        "supergrok" => Some("grok"),
        _ => None,
    }
}

pub fn native_catalog(mut catalog: CloudAgentModels, provider: &str) -> CloudAgentModels {
    catalog.id = HarnessId::Zuse;
    catalog.name = "Zuse".into();
    let prefix = if provider == "codex" {
        "chatgpt"
    } else {
        "supergrok"
    };
    catalog.default_model = format!("{prefix}/{}", catalog.default_model);
    for model in &mut catalog.models {
        model.id = format!("{prefix}/{}", model.id);
        model.options.clear();
        model.reasoning_levels = vec![
            crate::ReasoningLevel::Low,
            crate::ReasoningLevel::Medium,
            crate::ReasoningLevel::High,
        ];
    }
    catalog
}

/// Authenticated additive policy snapshot delivered before the next command.
pub const LIVE_CATALOG_CAPABILITY: &str = "rust-live-catalog-v1";
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogUpdate {
    pub version: u32,
    pub policy_revision: i64,
    /// An agent this build can't read is left out, never the whole update.
    #[serde(deserialize_with = "crate::skew::known_entries")]
    pub catalogs: std::collections::BTreeMap<String, CloudAgentModels>,
}
impl CatalogUpdate {
    pub fn accepts_revision(&self, revision: i64) -> bool {
        self.version == 1 && revision > 0 && revision <= self.policy_revision
    }
    pub fn extends(&self, previous: &Self) -> bool {
        (self.policy_revision > previous.policy_revision || self == previous)
            && self.accepts_revision(previous.policy_revision)
            && self.catalogs.len() == previous.catalogs.len()
            && previous.catalogs.iter().all(|(key, old)| {
                self.catalogs.get(key).is_some_and(|new| {
                    new.id == old.id
                        && (new.default_model == old.default_model
                            || old.default_needs_repair() && new.has_models_and_valid_default())
                        && old.models.iter().all(|m| new.models.iter().any(|n| n == m))
                })
            })
    }
}

/// Agents whose model list is what the agent itself advertises once signed
/// in (Antigravity's ACP model options), not a provider endpoint. The cloud
/// learns it from the computer that runs the agent, through
/// [`AdvertisedModels`], and shows it as the local picker does.
pub fn advertises_own_models(harness: HarnessId) -> bool {
    matches!(harness, HarnessId::Antigravity)
}

/// The most models one advertised list may carry.
pub const ADVERTISED_MODELS_LIMIT: usize = 64;

/// `POST /v1/cloud/workspaces/{id}/runtime/agent-models`: the picker rows a
/// computer's signed-in agent advertises, built by the same code the local
/// engine uses (`AcpHarness::model_catalog`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdvertisedModels {
    pub agent: String,
    pub models: Vec<Model>,
}

impl AdvertisedModels {
    /// Bounded, printable, and only for an agent that advertises its own list.
    pub fn valid(&self) -> bool {
        let short = |s: &str| !s.is_empty() && s.len() <= 200 && !s.chars().any(char::is_control);
        let harness = match self.agent.as_str() {
            "antigravity" => HarnessId::Antigravity,
            _ => return false,
        };
        advertises_own_models(harness)
            && !self.models.is_empty()
            && self.models.len() <= ADVERTISED_MODELS_LIMIT
            && self.models.iter().enumerate().all(|(index, model)| {
                valid_model_id(&model.id)
                    && short(&model.label)
                    && model.description.as_deref().is_none_or(|d| d.len() <= 400)
                    && model.reasoning_levels.len() <= 8
                    && model.options.len() <= 8
                    && !model.unlimited
                    && !self.models[..index].iter().any(|m| m.id == model.id)
            })
            && serde_json::to_vec(self).is_ok_and(|bytes| bytes.len() <= 48 * 1024)
    }
}

/// Model ids are passed as arguments/protocol strings, never shell text.
pub fn valid_model_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && !id.starts_with('-')
        && id.bytes().all(|b| b.is_ascii_graphic())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn catalog() -> CloudAgentModels {
        serde_json::from_value(serde_json::json!({"id":"codex","name":"Codex","defaultModel":"old","models":[{"id":"old","label":"Certified"}]})).unwrap()
    }
    #[test]
    fn merge_preserves_certification_and_marks_new_models() {
        let mut base = catalog();
        let mut live = base.models[0].clone();
        live.label = "Changed".into();
        base.merge_live(vec![live.clone()]);
        live.id = "new-model".into();
        base.merge_live(vec![live.clone(), live]);
        assert_eq!(base.models.len(), 2);
        assert_eq!(base.default_model, "old");
        assert_eq!(base.models[0].label, "Certified");
        assert_eq!(base.models[1].description.as_deref(), Some("New"));
    }
    /// Prod 2026-12-21: cloud listed only the base's two curated Antigravity
    /// models while the same account listed Gemini 4 Neon locally.
    #[test]
    fn an_advertised_list_is_shown_in_its_order_and_still_extends_the_old_catalog() {
        let level = |levels: &[&str]| -> serde_json::Value { serde_json::json!(levels) };
        let mut curated: CloudAgentModels = serde_json::from_value(serde_json::json!({
            "id":"antigravity","name":"Antigravity","defaultModel":"gemini-3.7-flash","models":[
                {"id":"gemini-3.7-flash","label":"Gemini 3.7 Flash","reasoningLevels":level(&["low","medium","high"])},
                {"id":"gemini-3.1-pro","label":"Gemini 3.1 Pro","reasoningLevels":level(&["low","high"])},
                {"id":"gemini-retired","label":"Gemini Retired"}]}))
        .unwrap();
        let advertised: Vec<Model> = serde_json::from_value(serde_json::json!([
            {"id":"gemini-4-neon","label":"Gemini 4 Neon","reasoningLevels":level(&["low","high"])},
            {"id":"gemini-3.7-flash","label":"Gemini 3.7 Flash","reasoningLevels":level(&["low","medium","high"])},
            {"id":"gemini-3.1-pro","label":"Gemini 3.1 Pro","reasoningLevels":level(&["low","high"])}]))
        .unwrap();
        let before = CatalogUpdate {
            version: 1,
            policy_revision: 1,
            catalogs: [("antigravity".into(), curated.clone())].into(),
        };
        assert!(curated.merge_discovered(advertised.clone()));
        let ids: Vec<_> = curated.models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "gemini-4-neon",
                "gemini-3.7-flash",
                "gemini-3.1-pro",
                "gemini-retired"
            ]
        );
        assert_eq!(curated.models[..3], advertised[..], "no New tag, same rows");
        assert_eq!(curated.default_model, "gemini-3.7-flash");
        assert!(!curated.merge_discovered(advertised), "idempotent");
        let after = CatalogUpdate {
            version: 1,
            policy_revision: 2,
            catalogs: [("antigravity".into(), curated)].into(),
        };
        assert!(
            after.extends(&before),
            "computers accept the reordered list"
        );
        let report = AdvertisedModels {
            agent: "antigravity".into(),
            models: after.catalogs["antigravity"].models.clone(),
        };
        assert!(report.valid());
        let mut wrong_agent = report.clone();
        wrong_agent.agent = "codex".into();
        assert!(
            !wrong_agent.valid(),
            "only agents that advertise their own list"
        );
        let mut duplicate = report.clone();
        duplicate.models.push(duplicate.models[0].clone());
        assert!(!duplicate.valid());
        let mut unlimited = report;
        unlimited.models[0].unlimited = true;
        assert!(!unlimited.valid(), "a computer never grants Unlimited");
    }
    #[test]
    fn updates_only_extend_the_same_installed_catalog() {
        let before = CatalogUpdate {
            version: 1,
            policy_revision: 1,
            catalogs: [("codex".into(), catalog())].into(),
        };
        let mut after = before.clone();
        after.policy_revision = 2;
        let mut new = catalog().models.remove(0);
        new.id = "future-model".into();
        after
            .catalogs
            .get_mut("codex")
            .unwrap()
            .merge_live(vec![new]);
        assert!(after.extends(&before));
        assert!(after.accepts_revision(1));
        assert!(!before.extends(&after));
        after.catalogs.get_mut("codex").unwrap().models.remove(0);
        assert!(!after.extends(&before));
        let mut changed = after.clone();
        changed.catalogs.get_mut("codex").unwrap().default_model = "future-model".into();
        assert!(!changed.extends(&before), "a valid default stays fixed");
        for id in ["", " model", "bad\nmodel", "--flag"] {
            assert!(!valid_model_id(id));
        }
    }
    #[test]
    fn a_repaired_default_extends_a_catalog_whose_default_was_invalid() {
        // Production 2026-12-18: a computer held a Zuse catalog with an empty
        // default plus subscription models; the server's repaired default was
        // refused as an invalid update, so every message failed.
        let mut zuse = catalog();
        zuse.id = HarnessId::Zuse;
        zuse.default_model = String::new();
        let before = CatalogUpdate {
            version: 1,
            policy_revision: 2,
            catalogs: [("zuse".into(), zuse)].into(),
        };
        let mut after = before.clone();
        after.policy_revision = 3;
        after.catalogs.get_mut("zuse").unwrap().default_model = "old".into();
        assert!(after.extends(&before));
        after.catalogs.get_mut("zuse").unwrap().default_model = "missing".into();
        assert!(!after.extends(&before), "only to a valid default");
    }
}
