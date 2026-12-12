//! Launch choices supplied by the cloud runtime, independent of local installations.
use crate::{HarnessId, Model};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAgentCatalog {
    pub providers: Vec<CloudAgentModels>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAgentModels {
    pub id: HarnessId,
    pub name: String,
    pub default_model: String,
    pub models: Vec<Model>,
}

impl CloudAgentModels {
    /// Certification describes the image, not a provider model allowlist.
    /// Unknown model capabilities are validated by the provider CLI. Host policy
    /// and the installed harness binding still apply to every run.
    pub fn launch_model(&self, id: &str) -> Option<std::borrow::Cow<'_, Model>> {
        if let Some(model) = self.resolve_model(id) {
            return Some(std::borrow::Cow::Borrowed(model));
        }
        if !matches!(
            self.id,
            HarnessId::Codex
                | HarnessId::ClaudeCode
                | HarnessId::Grok
                | HarnessId::Antigravity
                | HarnessId::Zuse
        ) {
            return None;
        }
        valid_model_id(id).then(|| {
            std::borrow::Cow::Owned(Model {
                id: id.into(),
                label: id.into(),
                description: None,
                reasoning_levels: vec![],
                options: self
                    .models
                    .iter()
                    .flat_map(|model| model.options.clone())
                    .collect(),
            })
        })
    }

    /// Keep certified labels and defaults; append newly discovered choices.
    pub fn merge_live(&mut self, models: Vec<Model>) {
        for mut model in models {
            if valid_model_id(&model.id) && !self.models.iter().any(|m| m.id == model.id) {
                model.description = Some(match model.description {
                    Some(description) => format!("New · {description}"),
                    None => "New".into(),
                });
                self.models.push(model);
            }
        }
    }

    pub fn resolve_model(&self, id: &str) -> Option<&Model> {
        self.models.iter().find(|model| model.id == id).or_else(|| {
            let family = match (self.id, id) {
                (HarnessId::ClaudeCode, "sonnet") => "claude-sonnet-",
                (HarnessId::ClaudeCode, "opus") => "claude-opus-",
                (HarnessId::ClaudeCode, "haiku") => "claude-haiku-",
                (HarnessId::ClaudeCode, "fable") => "claude-fable-",
                _ => return None,
            };
            self.models
                .iter()
                .find(|model| model.id.starts_with(family))
        })
    }
}

/// The execution harness is native, while the grant remains provider-scoped.
/// Tested catalog metadata compatibility; unrelated to any installed CLI binary.
/// The control plane may advance it independently when the provider gates listings.
pub const CODEX_CATALOG_VERSION: &str = "0.177.1";
pub const NATIVE_MODELS_CAPABILITY: &str = "rust-native-models-v1";
pub fn native_provider(model: &str) -> Option<&'static str> {
    let rest = model.strip_prefix("cloud/")?;
    let (provider, id) = rest.split_once('/')?;
    if !valid_model_id(id) {
        return None;
    }
    match provider {
        "codex" => Some("codex"),
        "grok" => Some("grok"),
        _ => None,
    }
}
pub fn native_catalog(mut catalog: CloudAgentModels, provider: &str) -> CloudAgentModels {
    catalog.id = HarnessId::Zuse;
    catalog.name = "Zuse".into();
    catalog.default_model = format!("cloud/{provider}/{}", catalog.default_model);
    for model in &mut catalog.models {
        model.id = format!("cloud/{provider}/{}", model.id);
        model.options.clear();
        model.reasoning_levels = vec![
            crate::ReasoningLevel::Low,
            crate::ReasoningLevel::Medium,
            crate::ReasoningLevel::High,
        ];
    }
    catalog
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
    #[test]
    fn credits_catalog_does_not_admit_unknown_models() {
        let mut base = catalog();
        base.id = HarnessId::ClaudeProxy;
        assert!(base.launch_model("old").is_some());
        assert!(base.launch_model("future-model").is_none());
    }
    #[test]
    fn launch_keeps_new_ids_and_refuses_malformed_ids() {
        let base = catalog();
        assert_eq!(
            base.launch_model("future-model").unwrap().id,
            "future-model"
        );
        for id in ["", " model", "bad\nmodel", "--flag"] {
            assert!(base.launch_model(id).is_none());
        }
    }
}
