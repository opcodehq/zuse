//! Resolve advertised effort controls without inventing provider option values.
use crate::{Model, ModelOption, ReasoningLevel};
use serde_json::{Map, Value};

pub fn model_effort_option(model: &Model) -> Option<&ModelOption> {
    model.options.iter().find(|option| {
        matches!(
            option.id.as_str(),
            "effort" | "reasoning" | "reasoning_effort"
        ) && option.choices.len() > 1
    })
}

#[derive(Clone, Debug, PartialEq)]
pub enum EffortSetting {
    Reasoning(Option<ReasoningLevel>),
    Option {
        id: String,
        value: String,
        default: bool,
    },
}
#[derive(Clone, Debug, PartialEq)]
pub struct EffortStop {
    pub label: String,
    pub setting: EffortSetting,
}
#[derive(Clone, Debug, PartialEq)]
pub struct ModelEffort {
    pub label: String,
    pub stops: Vec<EffortStop>,
    pub selected: usize,
}
impl ModelEffort {
    pub fn option_id(&self) -> Option<&str> {
        match &self.stops.first()?.setting {
            EffortSetting::Option { id, .. } => Some(id),
            _ => None,
        }
    }
    /// Selecting a provider default removes only that explicit override.
    /// Unknown positions leave the entire run configuration untouched.
    pub fn select(
        &self,
        index: usize,
        reasoning: &mut Option<ReasoningLevel>,
        options: &mut Map<String, Value>,
    ) -> bool {
        match self.stops.get(index).map(|stop| &stop.setting) {
            Some(EffortSetting::Reasoning(value)) => *reasoning = *value,
            Some(EffortSetting::Option { id, value, default }) => {
                *reasoning = None;
                if *default {
                    options.remove(id);
                } else {
                    options.insert(id.clone(), Value::String(value.clone()));
                }
            }
            None => return false,
        }
        true
    }
}

pub fn model_effort(
    model: &Model,
    reasoning: Option<ReasoningLevel>,
    options: &Map<String, Value>,
) -> Option<ModelEffort> {
    if !model.reasoning_levels.is_empty() {
        let mut stops = vec![EffortStop {
            label: "Default".into(),
            setting: EffortSetting::Reasoning(None),
        }];
        stops.extend(
            model
                .reasoning_levels
                .iter()
                .copied()
                .map(|level| EffortStop {
                    label: reasoning_label(level).into(),
                    setting: EffortSetting::Reasoning(Some(level)),
                }),
        );
        let selected = stops
            .iter()
            .position(|stop| stop.setting == EffortSetting::Reasoning(reasoning))
            .unwrap_or(0);
        return Some(ModelEffort {
            label: "Reasoning".into(),
            stops,
            selected,
        });
    }
    let option = model_effort_option(model)?;
    let current = options
        .get(&option.id)
        .and_then(Value::as_str)
        .unwrap_or(&option.default_choice);
    let selected = option
        .choices
        .iter()
        .position(|choice| choice.id == current)
        .or_else(|| {
            option
                .choices
                .iter()
                .position(|choice| choice.id == option.default_choice)
        })
        .unwrap_or(0);
    Some(ModelEffort {
        label: option.label.clone(),
        selected,
        stops: option
            .choices
            .iter()
            .map(|choice| EffortStop {
                label: choice.label.clone(),
                setting: EffortSetting::Option {
                    id: option.id.clone(),
                    value: choice.id.clone(),
                    default: choice.id == option.default_choice,
                },
            })
            .collect(),
    })
}
fn reasoning_label(level: ReasoningLevel) -> &'static str {
    match level {
        ReasoningLevel::Minimal => "Minimal",
        ReasoningLevel::Low => "Low",
        ReasoningLevel::Medium => "Medium",
        ReasoningLevel::High => "High",
        ReasoningLevel::XHigh => "Extra high",
        ReasoningLevel::Max => "Max",
        ReasoningLevel::Ultra => "Ultra",
        ReasoningLevel::Persistent => "Persistent (24h)",
        ReasoningLevel::Ultracode => "Ultracode",
        ReasoningLevel::Ultrathink => "Ultrathink",
    }
}
