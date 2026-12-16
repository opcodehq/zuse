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
                || (state.selected_chat.is_none() && state.cloud_project.is_some()))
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
                let changed = self.cloud.model_error.take().is_some() || self.cloud.model_waiting;
                self.cloud.model_waiting = false;
                if self.cloud.catalog.as_ref() == Some(&catalog) {
                    if changed {
                        cx.notify();
                    }
                    return;
                }
                self.model_menu.hover.cancel();
                super::remember_model_labels(
                    catalog
                        .providers
                        .iter()
                        .flat_map(|provider| provider.models.iter()),
                );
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
        if !self.cloud_models_active(cx) || self.cloud.task_binding.is_some() {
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
        if !self.cloud_models_active(cx) || self.cloud_model_ready(cx) {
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
