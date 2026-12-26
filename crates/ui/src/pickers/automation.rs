//! The composer's model menu bound to an automation's agent: the same rows,
//! brand marks and reasoning card, but picks edit the automation's
//! [`ChatConfig`] and the catalog comes from the device that runs it.
use super::*;

pub(super) struct AutomationBinding {
    /// The host device when it isn't this machine (`None` = local).
    pub device: Option<String>,
    pub choice: ChatConfig,
    /// The choice runs on a new cloud computer (Slack settings): the rows
    /// are the workspace's cloud offers, the member's connected agents and
    /// credit models, not a device's installed agents.
    pub cloud: bool,
    /// The Model field of the New Intern dialog. An Intern's model carries
    /// no reasoning level, so none is offered.
    pub dialog: bool,
}

/// The automation's agent after a pick in the bound model menu. The owner
/// keeps its own copy; sandbox and plan stay whatever the owner set.
pub struct AutomationModelPicked(pub ChatConfig);

impl gpui::EventEmitter<AutomationModelPicked> for Pickers {}

impl Pickers {
    pub fn new_for_automation(
        state: Entity<AppState>,
        choice: ChatConfig,
        device: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut picker = Self::build(
            state,
            None,
            false,
            Some(AutomationBinding {
                device,
                choice,
                cloud: false,
                dialog: false,
            }),
            cx,
        );
        picker.sync_automation_draft();
        picker
    }

    /// The model menu bound to a choice new cloud computers run (Slack
    /// settings): the same rows as a new cloud chat, the workspace's
    /// connected agents and credit models. Picks surface as
    /// [`AutomationModelPicked`] and never touch the composer.
    pub fn new_for_cloud_choice(
        state: Entity<AppState>,
        choice: ChatConfig,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut picker = Self::build(
            state,
            None,
            false,
            Some(AutomationBinding {
                device: None,
                choice,
                cloud: true,
                dialog: false,
            }),
            cx,
        );
        picker.sync_automation_draft();
        picker
    }

    /// The New Intern dialog's Model field: the agents of the computer the
    /// Intern will run on, or this workspace's cloud offers.
    pub(crate) fn new_for_intern(
        state: Entity<AppState>,
        choice: ChatConfig,
        device: Option<String>,
        cloud: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut picker = Self::build(
            state,
            None,
            false,
            Some(AutomationBinding {
                device,
                choice,
                cloud,
                dialog: true,
            }),
            cx,
        );
        picker.sync_automation_draft();
        picker
    }

    pub(super) fn in_dialog(&self) -> bool {
        self.automation
            .as_ref()
            .is_some_and(|binding| binding.dialog)
    }

    pub(super) fn is_cloud_choice(&self) -> bool {
        self.automation
            .as_ref()
            .is_some_and(|binding| binding.cloud)
    }

    pub(super) fn is_automation(&self) -> bool {
        self.automation.is_some()
    }

    /// Follow the editor: another session's agent, or another host device
    /// (whose catalog then reloads, keeping the old rows on screen).
    pub fn set_automation_state(
        &mut self,
        state: Entity<AppState>,
        choice: ChatConfig,
        device: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.state != state {
            self.state = state;
            self.invalidate_device_catalogs();
        }
        self.set_automation_target(choice, device, cx);
    }

    pub fn set_automation_target(
        &mut self,
        choice: ChatConfig,
        device: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(binding) = &mut self.automation else {
            return;
        };
        let device_changed = binding.device != device;
        if !device_changed && binding.choice == choice {
            return;
        }
        binding.device = device;
        binding.choice = choice;
        if device_changed {
            self.invalidate_device_catalogs();
        }
        self.sync_automation_draft();
        self.catalog_rev += 1;
        cx.notify();
    }

    pub(super) fn automation_device(&self) -> Option<Option<String>> {
        self.automation
            .as_ref()
            .map(|binding| binding.device.clone())
    }

    /// Picks reach the automation, never the composer's draft or memory.
    pub(super) fn pick_automation_choice(
        &mut self,
        mut choice: ChatConfig,
        cx: &mut Context<Self>,
    ) {
        to_wire(&mut choice.harness, &mut choice.model_options);
        let Some(binding) = &mut self.automation else {
            return;
        };
        if binding.dialog {
            choice.reasoning = None;
        }
        binding.choice = choice.clone();
        self.sync_automation_draft();
        self.catalog_rev += 1;
        cx.emit(AutomationModelPicked(choice));
        cx.notify();
    }

    pub(super) fn reset_automation_reasoning(&mut self, cx: &mut Context<Self>) {
        if let Some(mut choice) = self
            .automation
            .as_ref()
            .map(|binding| binding.choice.clone())
            && choice.reasoning.take().is_some()
        {
            self.pick_automation_choice(choice, cx);
        }
    }

    fn sync_automation_draft(&mut self) {
        if let Some(binding) = &self.automation {
            self.config.harness = Some(chat_provider(&binding.choice));
            self.config.model = binding.choice.model.clone();
            self.config.reasoning = binding.choice.reasoning;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pickers::tests::{bare_model, descriptor};

    fn agent() -> ChatConfig {
        ChatConfig {
            harness: HarnessId::ClaudeCode,
            model: None,
            reasoning: None,
            model_options: Default::default(),
            sandbox: SandboxLevel::WorkspaceWrite,
            plan: false,
        }
    }

    #[gpui::test]
    fn picks_edit_the_automation_agent_not_the_composer(cx: &mut gpui::TestAppContext) {
        let state = cx.new(|_| {
            let mut state = AppState::new();
            state.local_device_id = Some("local".into());
            state
        });
        let picker =
            cx.new(|cx| Pickers::new_for_automation(state, agent(), Some("remote".into()), cx));
        let picked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        cx.update({
            let picked = picked.clone();
            |cx| {
                cx.subscribe(&picker, move |_, event: &AutomationModelPicked, _| {
                    picked.borrow_mut().push(event.0.clone())
                })
                .detach()
            }
        });
        picker.update(cx, |picker, cx| {
            // The host device runs the agent, so its catalog is the source.
            assert_eq!(picker.space_target(cx).as_deref(), Some("remote"));
            assert!(!picker.harness_locked(cx));
            let mut deep = bare_model("deep", "Deep");
            deep.reasoning_levels = vec![ReasoningLevel::Low, ReasoningLevel::High];
            let mut codex = descriptor(HarnessId::Codex, "Codex");
            codex.reasoning_levels = vec![ReasoningLevel::Low, ReasoningLevel::High];
            picker.harnesses = Loadable::Ready(vec![
                descriptor(HarnessId::ClaudeCode, "Claude Code"),
                codex,
            ]);
            picker.models.insert(
                HarnessId::Codex,
                Loadable::Ready(vec![bare_model("codex-model", "Codex model")]),
            );
            picker.models.insert(
                HarnessId::ClaudeCode,
                Loadable::Ready(vec![bare_model("fast", "Fast"), deep]),
            );
            picker.pick_model("deep".into(), cx);
            picker.pick_reasoning(ReasoningLevel::High, cx);
            assert_eq!(picker.selection(cx).model_id, Some("deep"));
            assert_eq!(picker.selection(cx).reasoning(), Some(ReasoningLevel::High));
            // Another agent starts on its own default model and effort.
            picker.pick_harness(HarnessId::Codex, cx);
        });
        let picked = picked.borrow();
        assert_eq!(picked.len(), 3);
        assert_eq!(picked[0].model.as_deref(), Some("deep"));
        assert_eq!(picked[1].reasoning, Some(ReasoningLevel::High));
        assert_eq!(picked[2].harness, HarnessId::Codex);
        assert_eq!(picked[2].model, None);
        assert_eq!(picked[2].reasoning, None);
        // Permissions stay the form's own.
        assert!(
            picked
                .iter()
                .all(|c| c.sandbox == SandboxLevel::WorkspaceWrite)
        );
        picker.update(cx, |picker, _| {
            // Nothing leaked into the composer's sticky last-used memory.
            assert_eq!(picker.defaults.model_for(HarnessId::ClaudeCode), None);
            assert_eq!(picker.defaults.reasoning, None);
        });
    }

    #[gpui::test]
    fn cloud_choice_lists_cloud_offers_and_picks_stay_out_of_the_composer(
        cx: &mut gpui::TestAppContext,
    ) {
        let state = cx.new(|_| AppState::new());
        let picker = cx.new(|cx| Pickers::new_for_cloud_choice(state, agent(), cx));
        let picked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        cx.update({
            let picked = picked.clone();
            |cx| {
                cx.subscribe(&picker, move |_, event: &AutomationModelPicked, _| {
                    picked.borrow_mut().push(event.0.clone())
                })
                .detach()
            }
        });
        picker.update(cx, |picker, cx| {
            // Rows are the cloud offers (connected agents and credit
            // models), never this device's installed agents.
            assert!(picker.cloud_models_active(cx));
            picker.receive_cloud_models(
                serde_json::json!({"providers":[
                    {"id":"codex","name":"Codex","defaultModel":"gpt","models":[
                        {"id":"gpt","label":"GPT"}]},
                    {"id":"zuse","name":"Zuse","defaultModel":"","models":[
                        {"id":"managed/sonnet","label":"Sonnet"}]}
                ]}),
                cx,
            );
            picker.pick_harness(HarnessId::Zuse, cx);
            picker.pick_model("managed/sonnet".into(), cx);
        });
        let picked = picked.borrow();
        let last = picked.last().expect("a pick reaches the owner");
        assert_eq!(last.harness, HarnessId::Zuse);
        assert_eq!(last.model.as_deref(), Some("managed/sonnet"));
        picker.update(cx, |picker, _| {
            assert_eq!(picker.defaults.model_for(HarnessId::Zuse), None);
        });
    }

    #[gpui::test]
    fn detail_edits_pin_the_model_and_reasoning_can_reset_independently(
        cx: &mut gpui::TestAppContext,
    ) {
        use zuse_providers::claude::{CONNECTION_OPTION, PROXY_CONNECTION};

        let state = cx.new(|_| AppState::new());
        let mut choice = agent();
        choice
            .model_options
            .insert(CONNECTION_OPTION.into(), PROXY_CONNECTION.into());
        let picker = cx.new(|cx| Pickers::new_for_automation(state, choice, None, cx));
        picker.update(cx, |picker, cx| {
            let harness = HarnessId::ClaudeProxy;
            assert_eq!(picker.selection(cx).harness, Some(harness));
            let mut model = bare_model("long", "Long");
            model.reasoning_levels = vec![ReasoningLevel::High];
            model.options = serde_json::from_value(serde_json::json!([
                {"id":"contextWindow","label":"Context","defaultChoice":"200k",
                 "choices":[{"id":"200k","label":"200K"},{"id":"1m","label":"1M"}]}
            ]))
            .unwrap();
            picker.harnesses = Loadable::Ready(vec![descriptor(harness, "Claude Proxy")]);
            picker.models.insert(harness, Loadable::Ready(vec![model]));
            picker.active = picker.selected_model_index(cx);
            picker.set_detail_option(
                harness,
                "long",
                "contextWindow".into(),
                "1m".into(),
                false,
                cx,
            );

            let choice = picker.bound_choice().unwrap();
            assert_eq!(choice.model.as_deref(), Some("long"));
            assert_eq!(choice.reasoning, None);
            assert_eq!(choice.model_options["contextWindow"], "1m");
            assert_eq!(choice.model_options[CONNECTION_OPTION], PROXY_CONNECTION);

            picker.pick_reasoning(ReasoningLevel::High, cx);
            picker.reset_automation_reasoning(cx);
            let choice = picker.bound_choice().unwrap();
            assert_eq!(choice.model.as_deref(), Some("long"));
            assert_eq!(choice.reasoning, None);
            assert_eq!(choice.model_options["contextWindow"], "1m");
        });
    }
}
