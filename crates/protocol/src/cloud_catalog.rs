//! Launch choices supplied by the cloud runtime, independent of local installations.
use crate::{HarnessId, Model};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAgentCatalog {
    pub providers: Vec<CloudAgentModels>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAgentModels {
    pub id: HarnessId,
    pub name: String,
    pub default_model: String,
    pub models: Vec<Model>,
}

pub const MANAGED_INFERENCE_CAPABILITY: &str = "rust-managed-inference-v1";

pub fn is_managed_inference(agent: &str, model: &str) -> bool {
    agent == "zuse"
        && model
            .strip_prefix("managed/")
            .is_some_and(|slug| !slug.is_empty())
}

impl CloudAgentModels {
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
