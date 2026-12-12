//! Remembered choices stay scoped to their provider and exact model identity.
use crate::{Model, ReasoningLevel};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RememberedModelConfig {
    pub provider: String,
    pub model: Option<String>,
    pub reasoning: Option<ReasoningLevel>,
    pub model_options: Map<String, Value>,
}
impl RememberedModelConfig {
    pub fn apply_to(&self, previous: &Value, sandbox: crate::SandboxLevel) -> Value {
        let mut config = if previous.is_object() {
            previous.clone()
        } else {
            serde_json::json!({"sandbox":sandbox})
        };
        config["harness"] = serde_json::json!(self.provider);
        config["model"] = serde_json::json!(self.model);
        config["reasoning"] = serde_json::json!(self.reasoning);
        config["modelOptions"] = serde_json::json!(self.model_options);
        config
    }

    pub fn normalize_for(&mut self, model: &Model) {
        if !model.reasoning_levels.is_empty()
            && self
                .reasoning
                .is_some_and(|level| !model.reasoning_levels.contains(&level))
        {
            self.reasoning = None;
        }
        self.model_options.retain(|id, value| {
            model.options.iter().any(|option| {
                option.id == *id
                    && value.as_str().is_some_and(|value| {
                        value != option.default_choice
                            && option.choices.iter().any(|choice| choice.id == value)
                    })
            })
        });
    }
}

pub(super) fn normalize_history(history: &mut Vec<RememberedModelConfig>) {
    let mut seen = std::collections::HashSet::new();
    let mut bytes = 0usize;
    history.retain(|entry| {
        if entry.provider.len() > 128
            || entry.model.as_ref().is_some_and(|model| model.len() > 1024)
            || entry.model_options.len() > 32
        {
            return false;
        }
        let size = serde_json::to_string(entry).map_or(usize::MAX, |text| text.len());
        if size > 4096 || bytes.saturating_add(size) > 24 * 1024 || seen.len() >= 16 {
            return false;
        }
        if !seen.insert((entry.provider.clone(), entry.model.clone())) {
            return false;
        }
        bytes += size;
        true
    });
}
