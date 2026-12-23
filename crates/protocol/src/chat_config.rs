//! Changes name the fields they own, so coalescing preserves other choices.
use crate::{ChatConfig, SandboxLevel};

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ChatConfigPatch {
    model: Option<ChatConfig>,
    sandbox: Option<SandboxLevel>,
    plan: Option<bool>,
}

impl ChatConfigPatch {
    pub fn model(config: ChatConfig) -> Self {
        Self {
            model: Some(config),
            ..Self::default()
        }
    }

    pub fn sandbox(sandbox: SandboxLevel) -> Self {
        Self {
            sandbox: Some(sandbox),
            ..Self::default()
        }
    }

    pub fn plan(plan: bool) -> Self {
        Self {
            plan: Some(plan),
            ..Self::default()
        }
    }

    pub fn merge(&mut self, newer: Self) {
        if newer.model.is_some() {
            self.model = newer.model;
        }
        if newer.sandbox.is_some() {
            self.sandbox = newer.sandbox;
        }
        if newer.plan.is_some() {
            self.plan = newer.plan;
        }
    }

    /// What `chosen` changes about `current`; all of it when nothing was
    /// chosen before.
    pub fn between(current: Option<&ChatConfig>, chosen: ChatConfig) -> Self {
        let sandbox = chosen.sandbox;
        let plan = chosen.plan;
        let model = current.is_none_or(|current| {
            current.harness != chosen.harness
                || current.model != chosen.model
                || current.reasoning != chosen.reasoning
                || current.model_options != chosen.model_options
        });
        Self {
            sandbox: current
                .is_none_or(|current| current.sandbox != sandbox)
                .then_some(sandbox),
            plan: current
                .is_none_or(|current| current.plan != plan)
                .then_some(plan),
            model: model.then_some(chosen),
        }
    }
    /// Without the settings that changed from `base` to `now`: somebody else
    /// picked those since.
    pub fn keep_unchanged(&mut self, base: Option<&ChatConfig>, now: &ChatConfig) {
        let theirs = Self::between(base, now.clone());
        if theirs.model.is_some() {
            self.model = None;
        }
        if theirs.sandbox.is_some() {
            self.sandbox = None;
        }
        if theirs.plan.is_some() {
            self.plan = None;
        }
    }
    /// The whole choice, when it names a model.
    pub fn complete(&self) -> Option<ChatConfig> {
        self.model.as_ref().map(|model| self.apply_to(model))
    }
    /// The same change for a conversation whose settings the server keeps.
    pub fn settings_pick(
        &self,
        payer: Option<crate::cloud_launch::Payer>,
    ) -> crate::messages::SettingsPick {
        crate::messages::SettingsPick {
            model: self.model.as_ref().and_then(|chosen| {
                Some(crate::messages::ModelPick {
                    harness: chosen.harness,
                    model: chosen.model.clone()?,
                    reasoning: chosen.reasoning,
                    model_options: chosen.model_options.clone(),
                    payer,
                })
            }),
            access: self.sandbox,
            plan: self.plan,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.model.is_none() && self.sandbox.is_none() && self.plan.is_none()
    }

    pub fn apply_to(&self, saved: &ChatConfig) -> ChatConfig {
        let mut config = saved.clone();
        if let Some(model) = &self.model {
            config.harness = model.harness;
            config.model = model.model.clone();
            config.reasoning = model.reasoning;
            config.model_options = model.model_options.clone();
        }
        if let Some(sandbox) = self.sandbox {
            config.sandbox = sandbox;
        }
        if let Some(plan) = self.plan {
            config.plan = plan;
        }
        config
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HarnessId;
    fn config(model: &str, sandbox: SandboxLevel) -> ChatConfig {
        ChatConfig {
            plan: false,
            harness: HarnessId::Codex,
            model: Some(model.into()),
            reasoning: None,
            model_options: Default::default(),
            sandbox,
        }
    }
    #[test]
    fn model_edits_keep_the_latest_host_permission() {
        let patch = ChatConfigPatch::model(config("next", SandboxLevel::DangerFullAccess));
        let mut saved = config("old", SandboxLevel::Auto);
        saved.plan = true;
        let result = patch.apply_to(&saved);
        assert_eq!(result.model.as_deref(), Some("next"));
        assert_eq!(result.sandbox, SandboxLevel::Auto);
        assert!(result.plan);
    }
}
