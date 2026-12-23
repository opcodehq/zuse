//! Cloud launch choices come from the prepared runtime's catalogue, not the viewer's CLIs.
use super::*;
use serde_json::Value;
use zuse_protocol::cloud_catalog::CloudAgentCatalog;

impl Pickers {
    pub(super) fn receive_cloud_model_error(
        &mut self,
        error: zuse_rpc::RpcError,
        cx: &mut Context<Self>,
    ) {
        // A completed read must leave loading, even for transient failures.
        self.cloud.model_waiting = false;
        if self.cloud.catalog.is_none() {
            let provider = self
                .cloud
                .task_binding
                .as_ref()
                .map(|binding| binding.provider.as_str())
                .unwrap_or_default();
            let catalog = self.cloud_context_catalog(&self.cloud.context, provider, cx);
            if super::cloud::usable_catalog(&catalog) {
                self.receive_cloud_models(catalog, cx);
            }
        }
        if self.cloud.catalog.is_some() {
            cx.notify();
            return;
        }
        let error = error.to_string();
        let error = if error.contains("Sign in to access cloud workspaces") {
            "Cloud could not connect to your signed-in account. Restart GPUI or reconnect in Settings → General.".to_owned()
        } else {
            error
        };
        self.cloud.set_context_error(error.clone());
        let message = "Cloud models are unavailable. Retry.".to_owned();
        self.cloud.model_error = Some(message.clone());
        self.cloud.harnesses = Loadable::Error(message);
        cx.notify();
    }

    pub(crate) fn finish_cloud_launch(&mut self, cx: &mut Context<Self>) {
        self.freeze_cloud_launch(false, cx);
        self.source_picker
            .update(cx, |picker, cx| picker.clear_selection(cx));
    }
    pub(crate) fn freeze_cloud_launch(&mut self, frozen: bool, cx: &mut Context<Self>) {
        self.cloud.frozen = frozen;
        if frozen {
            self.close(cx);
            self.source_picker
                .update(cx, |picker, cx| picker.dismiss(cx));
        }
        cx.notify();
    }

    pub(crate) fn cloud_launch_frozen(&self) -> bool {
        self.cloud.frozen && !self.is_settings_model()
    }

    pub(super) fn cloud_models_active(&self, cx: &App) -> bool {
        if self.is_cloud_choice() {
            return true;
        }
        let state = self.state.read(cx);
        !self.is_settings_model()
            && !self.is_automation()
            && (self.cloud.task_binding.is_some()
                || self.on_cloud_computer(cx)
                || (state.selected_chat.is_none() && state.cloud_project.is_some()))
    }

    /// This composer belongs to a computer in Cloud that is opened like
    /// another computer (a cloud Intern's, its threads'), not a cloud chat
    /// bound through [`Self::bind_cloud_task`]. Its models are the
    /// workspace's Cloud offers, read through this computer's controller,
    /// exactly as a cloud chat's: never the computer's own engine lists.
    /// Those need a direct connection to the computer, which a team
    /// computer never answers, and they leave out every credit model a
    /// chat in Cloud may run (2026-12-21, "Checking available agents…"
    /// forever on a team cloud Intern).
    pub(super) fn on_cloud_computer(&self, cx: &App) -> bool {
        !self.is_settings_model()
            && !self.is_automation()
            && self.cloud.task_binding.is_none()
            && self.state.read(cx).hosted_on_cloud_computer
    }

    pub(super) fn receive_cloud_models(&mut self, value: Value, cx: &mut Context<Self>) {
        let previous = self.highlighted_model(cx);
        match serde_json::from_value::<CloudAgentCatalog>(value) {
            Ok(mut catalog)
                if catalog
                    .providers
                    .iter()
                    .any(|agent| !agent.models.is_empty()) =>
            {
                // Offers already list exactly the credit models this member
                // can pay for. Only an older catalogue is narrowed to the
                // credit models the chat's computer was sealed with, and
                // never below the model the chat runs on.
                if let Some(binding) = &self.cloud.task_binding
                    && !self.cloud_offers_published()
                {
                    let running = binding
                        .choice
                        .iter()
                        .chain(binding.running_choice.iter())
                        .filter_map(|choice| choice.model.clone())
                        .collect::<Vec<_>>();
                    for agent in &mut catalog.providers {
                        agent.models.retain(|model| {
                            !super::is_billed_by_zuse(&model.id)
                                || binding.managed_models.contains(&model.id)
                                || running.contains(&model.id)
                        });
                    }
                    catalog.providers.retain(|agent| !agent.models.is_empty());
                }
                // The same offer rule as this computer's lists: a cloud
                // computer offers every credit model the server lists.
                // Rows are named once, here: a refresh whose rows only carry
                // their ids keeps the names earlier catalogs gave them.
                for agent in &mut catalog.providers {
                    super::offered_rows(
                        zuse_protocol::model_offer::Placement::Cloud,
                        &mut agent.models,
                    );
                    zuse_protocol::model_names::name_rows(&mut agent.models);
                }
                let changed = self.cloud.model_error.take().is_some() || self.cloud.model_waiting;
                self.cloud.model_waiting = false;
                if self.cloud.catalog.as_ref() == Some(&catalog) {
                    if changed {
                        cx.notify();
                    }
                    return;
                }
                self.model_menu.hover.cancel();
                // Cloud names are saved like local ones, so a restarted app
                // names a cloud chat's model before its catalog arrives.
                let fresh = self.defaults.remember_labels(
                    catalog
                        .providers
                        .iter()
                        .flat_map(|provider| provider.models.iter())
                        .map(|model| (model.id.as_str(), model.label.as_str())),
                );
                if fresh {
                    self.save_defaults();
                }
                self.cloud.models = catalog
                    .providers
                    .iter()
                    .map(|provider| (provider.id, Loadable::Ready(provider.models.clone())))
                    .collect();
                self.cloud.harnesses = Loadable::Ready(
                    catalog
                        .providers
                        .iter()
                        .map(|provider| HarnessDescriptor {
                            id: provider.id,
                            name: provider.name.clone(),
                            supports_steering: false,
                            steering_mode: zuse_protocol::SteeringMode::TurnBoundary,
                            reasoning_levels: vec![],
                            installed: true,
                            can_install: false,
                            enabled: Some(true),
                            signed_in: None,
                            claude_default: false,
                        })
                        .collect(),
                );
                self.cloud.catalog = Some(catalog);
                self.cloud.offers = self.cloud_offers();
            }
            Ok(_) | Err(_) => {
                self.cloud.model_waiting = false;
                let message = "Cloud models are unavailable. Retry.".to_owned();
                self.cloud.model_error = Some(message.clone());
                if self.cloud.catalog.is_none() {
                    self.cloud.harnesses = Loadable::Error(message);
                }
            }
        }
        self.catalog_rev += 1;
        self.restore_model_highlight(previous, cx);
        cx.notify();
    }

    /// A Cloud model is chosen: the new chat's selection names a listed
    /// model, or a started chat has its saved choice (credit models
    /// included), whatever the catalogue currently lists.
    pub(crate) fn cloud_model_ready(&self, cx: &App) -> bool {
        self.cloud_models_active(cx)
            && (self
                .cloud_task_choice()
                .is_some_and(|choice| choice.model.is_some())
                || self.selection(cx).model.is_some())
    }

    /// Whether a new cloud chat can pick reasoning and model options. Only
    /// the launch context's project rows carry `supportsModelConfiguration`;
    /// a canvas started from the sidebar's project list holds a row without
    /// it, so the flag is read from the matching context row too.
    pub(super) fn model_configuration_available(&self, cx: &App) -> bool {
        if !self.cloud_models_active(cx)
            || self.cloud.task_binding.is_some()
            || self.on_cloud_computer(cx)
        {
            return true;
        }
        let state = self.state.read(cx);
        let Some(project) = state.cloud_project.as_ref() else {
            return false;
        };
        project["supportsModelConfiguration"] == true
            || self.cloud.context_supports_model_configuration(project)
    }

    pub(crate) fn cloud_model_notice(&self, cx: &App) -> Option<(String, bool)> {
        // A chat on a cloud computer already runs on its own saved choice;
        // what the picker could not list shows inside the picker, with Retry.
        if !self.cloud_models_active(cx) || self.cloud_model_ready(cx) || self.on_cloud_computer(cx)
        {
            return None;
        }
        // Existing tasks carry an explicit saved choice independently of a
        // model-discovery read. Keep that choice during ordinary preparation
        // or reconnect; the conversation already owns its one progress row.
        // Errors remain available inside the model picker for an explicit edit.
        if self.cloud_task_choice().is_some()
            && (self.cloud.model_waiting
                || self.cloud.model_read_pending()
                || matches!(self.cloud.harnesses, Loadable::Idle | Loadable::Loading))
        {
            return None;
        }
        // Loading is quiet: the model picker shows its own placeholder, and a
        // tray row that appears on every chat switch only to vanish a moment
        // later reads as something going wrong.
        match &self.cloud.harnesses {
            Loadable::Error(error) => Some((error.clone(), true)),
            // Say what to connect when the Launch resolver found nothing.
            Loadable::Ready(_) => Some((
                self.selection(cx).cloud_refusal.map_or_else(
                    || "Choose a Cloud model before starting.".into(),
                    |refusal| refusal.message(zuse_protocol::cloud_launch::Purpose::NewChat),
                ),
                true,
            )),
            _ => None,
        }
    }

    pub(crate) fn refresh_cloud_models(&mut self, cx: &mut Context<Self>) {
        self.cloud.refresh();
        self.ensure_cloud(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod model_name_tests {
    use super::super::ModelName;
    use super::*;
    use serde_json::json;

    fn bound_picker(cx: &mut gpui::TestAppContext, model: &str) -> Entity<Pickers> {
        let (send, _receive) = tokio::sync::mpsc::channel(1);
        let (_replies, replies) = tokio::sync::mpsc::channel(1);
        let controller =
            crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(send, replies));
        let state = cx.new(|_| AppState::new());
        let picker = cx.new(|cx| Pickers::new(state, cx));
        let running = ChatConfig {
            harness: HarnessId::Zuse,
            model: Some(model.into()),
            reasoning: Some(ReasoningLevel::Medium),
            model_options: Default::default(),
            sandbox: SandboxLevel::WorkspaceWrite,
            plan: false,
        };
        picker.update(cx, |picker, cx| {
            picker.bind_cloud_task(
                crate::state::CloudTarget {
                    controller: controller.into(),
                    subject: "owner".into(),
                    organization: None,
                    workspace: "computer".into(),
                    initial_session: "chat".into(),
                },
                "boxd".into(),
                None,
                Default::default(),
                Some(running),
                cx,
            );
        });
        picker
    }

    fn catalog(rows: serde_json::Value) -> Value {
        json!({"providers":[{"id":"zuse","name":"Zuse","defaultModel":"","models":rows}]})
    }

    fn chip(picker: &Entity<Pickers>, cx: &mut gpui::TestAppContext) -> ModelName {
        picker.update(cx, |picker, cx| picker.selection(cx).name())
    }

    #[gpui::test]
    fn a_catalog_refresh_never_changes_the_chip(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let id = "chatgpt/gpt-chip-refresh";
        let picker = bound_picker(cx, id);
        let named = ModelName::Named("GPT Chip Refresh".into());
        picker.update(cx, |picker, cx| {
            picker.receive_cloud_models(
                catalog(json!([{"id":id,"label":"GPT Chip Refresh","reasoningLevels":["low","medium"]}])),
                cx,
            );
        });
        assert_eq!(chip(&picker, cx), named);
        // The catalog is cleared while the context reloads (the spinner).
        picker.update(cx, |picker, _| {
            picker.cloud.catalog = None;
            picker.cloud.models.clear();
            picker.cloud.harnesses = Loadable::Idle;
        });
        assert_eq!(chip(&picker, cx), named);
        // The refreshed catalog's row carries only its id.
        picker.update(cx, |picker, cx| {
            picker.receive_cloud_models(catalog(json!([{"id":id,"label":id}])), cx);
        });
        assert_eq!(chip(&picker, cx), named);
        // The refreshed catalog no longer lists the model at all.
        picker.update(cx, |picker, cx| {
            picker.receive_cloud_models(
                catalog(json!([{"id":"chatgpt/gpt-other-chip","label":"Other"}])),
                cx,
            );
        });
        assert_eq!(chip(&picker, cx), named);
    }

    #[gpui::test]
    fn a_prefixed_id_takes_its_agents_name(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        // Only the agent's own unprefixed id was ever named.
        zuse_protocol::model_names::remember("gpt-chip-prefixed", "GPT Chip Prefixed");
        let picker = bound_picker(cx, "chatgpt/gpt-chip-prefixed");
        assert_eq!(
            chip(&picker, cx),
            ModelName::Named("GPT Chip Prefixed".into())
        );
        picker.update(cx, |picker, cx| {
            picker.receive_cloud_models(
                catalog(json!([{"id":"chatgpt/gpt-chip-prefixed","label":"gpt-chip-prefixed"}])),
                cx,
            );
            let row = &picker.cloud.catalog.as_ref().unwrap().providers[0].models[0];
            assert_eq!(
                row.label, "GPT Chip Prefixed",
                "the picker row reads the same"
            );
        });
        assert_eq!(
            chip(&picker, cx),
            ModelName::Named("GPT Chip Prefixed".into())
        );
    }

    #[gpui::test]
    fn a_missing_model_still_reads_as_a_name(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let picker = bound_picker(cx, "chatgpt/gpt-7.7-unseen-chip");
        assert_eq!(
            chip(&picker, cx),
            ModelName::Named("GPT-7.7 Unseen Chip".into())
        );
        assert_eq!(
            super::super::model_name("chatgpt/gpt-7.7-unseen-chip"),
            "GPT-7.7 Unseen Chip"
        );
    }

    /// A cloud Intern's composer: its computer's state, opened like another
    /// computer, with the coordinator chat listed and running on a credit
    /// model.
    fn cloud_intern_picker(cx: &mut gpui::TestAppContext, model: &str) -> Entity<Pickers> {
        let config = json!({
            "harness":"zuse", "model":model, "reasoning":null,
            "modelOptions":{}, "sandbox":"workspace-write", "plan":false
        });
        let state = cx.new(|_| {
            let mut state = AppState::new();
            state.hosted_on_cloud_computer = true;
            state.computer_label = Some("Wiz 2.0".into());
            state.chats = vec![
                serde_json::from_value(json!({
                    "id":"coordinator", "deviceId":"intern-computer",
                    "createdAt":"2026-12-21T08:11:00Z", "archived":false, "config":config
                }))
                .unwrap(),
            ];
            state.selected_chat = Some("coordinator".into());
            state
        });
        cx.new(|cx| Pickers::new(state, cx))
    }

    fn zuse_ids(picker: &Entity<Pickers>, cx: &mut gpui::TestAppContext) -> Vec<String> {
        picker.update(cx, |picker, cx| {
            picker
                .catalog(cx)
                .models
                .get(&HarnessId::Zuse)
                .and_then(Loadable::ready)
                .map(|rows| rows.iter().map(|row| row.id.clone()).collect())
                .unwrap_or_default()
        })
    }

    /// 2026-12-21, prod 0.29.0: a cloud Intern's model picker showed
    /// "Checking available agents…" forever. Its composer listed models from
    /// the computer's own engine (which a team computer never answers, and
    /// which leaves out credit models), not the workspace's Cloud offers a
    /// cloud chat lists. Same offers in, same models out (ZAP-31).
    #[gpui::test]
    fn a_cloud_intern_lists_the_same_models_as_a_cloud_chat(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let sonnet = "managed/claude-sonnet-5";
        let offers = json!({"providers":[
            {"id":"zuse","name":"Zuse","defaultModel":"","models":[
                {"id":sonnet,"label":"Sonnet 5"},
                {"id":"managed/kimi-k3","label":"Kimi K3"}]},
            {"id":"codex","name":"Codex","defaultModel":"gpt","models":[
                {"id":"gpt","label":"GPT"}]}
        ]});
        let chat = bound_picker(cx, sonnet);
        // The cloud chat's computer was sealed with both credit models.
        chat.update(cx, |picker, _| {
            picker.cloud.task_binding.as_mut().unwrap().managed_models =
                [sonnet.to_owned(), "managed/kimi-k3".to_owned()].into();
        });
        let intern = cloud_intern_picker(cx, sonnet);
        for picker in [&chat, &intern] {
            picker.update(cx, |picker, cx| {
                assert!(picker.cloud_models_active(cx), "both read Cloud offers");
                picker.receive_cloud_models(offers.clone(), cx);
            });
        }
        assert_eq!(zuse_ids(&intern, cx), zuse_ids(&chat, cx));
        assert_eq!(zuse_ids(&intern, cx), vec![sonnet, "managed/kimi-k3"]);
        intern.update(cx, |picker, cx| {
            assert!(picker.on_cloud_computer(cx));
            let selection = picker.selection(cx);
            assert_eq!(selection.harness, Some(HarnessId::Zuse));
            assert_eq!(selection.model.map(|m| m.id.as_str()), Some(sonnet));
            // Reasoning and model options stay editable, and the composer
            // shows no launch notice for a chat that already runs.
            assert!(picker.model_configuration_available(cx));
            assert_eq!(picker.cloud_model_notice(cx), None);
            // The engine's own lists are never asked for.
            assert!(matches!(picker.harnesses, Loadable::Idle));
        });
    }

    /// A failed or impossible read ends in an error the picker shows with
    /// Retry, never an endless "Checking available agents…" (ZAP-32).
    #[gpui::test]
    fn a_cloud_intern_catalog_that_cannot_load_ends_in_an_error(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let intern = cloud_intern_picker(cx, "managed/claude-sonnet-5");
        intern.update(cx, |picker, cx| {
            // A failed context read.
            picker.receive_cloud_model_error(zuse_rpc::RpcError::Closed, cx);
            assert!(matches!(picker.catalog(cx).harnesses, Loadable::Error(_)));
            assert!(picker.cloud.model_error.is_some());
            // An empty catalogue.
            picker.cloud.harnesses = Loadable::Idle;
            picker.receive_cloud_models(json!({"providers":[]}), cx);
            assert!(matches!(picker.catalog(cx).harnesses, Loadable::Error(_)));
        });
        // Nothing to read with (no signed-in Cloud account here).
        let signed_out = cloud_intern_picker(cx, "managed/claude-sonnet-5");
        signed_out.update(cx, |picker, cx| {
            picker.ensure_cloud(cx);
            if crate::cloud_beta() && zuse_viewport::cloud_gate::enabled() {
                assert!(matches!(picker.catalog(cx).harnesses, Loadable::Error(_)));
            }
        });
    }

    /// Another computer's engine lists the models; while that computer is
    /// not connected nothing is on its way, so the picker says so with
    /// Retry instead of spinning (ZAP-32).
    #[gpui::test]
    fn an_offline_computer_says_why_its_models_are_missing(cx: &mut gpui::TestAppContext) {
        let state = cx.new(|_| {
            let mut state = AppState::new();
            state.computer_label = Some("Studio".into());
            state
        });
        let picker = cx.new(|cx| Pickers::new(state.clone(), cx));
        picker.update(cx, |picker, cx| {
            assert_eq!(picker.catalog_unreachable(cx), None);
        });
        state.update(cx, |state, _| state.remote_reconnecting = true);
        picker.update(cx, |picker, cx| {
            let message = picker.catalog_unreachable(cx).expect("a terminal state");
            assert!(message.starts_with("Studio isn't connected"), "{message}");
            assert!(message.ends_with("Retry."));
        });
    }
}
