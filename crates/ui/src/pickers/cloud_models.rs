//! Cloud launch choices come from the prepared runtime's catalogue, not the viewer's CLIs.
use super::*;
use serde_json::Value;
use zuse_protocol::cloud_catalog::CloudAgentCatalog;

pub(super) fn preparation_catalog_error(error: &zuse_rpc::RpcError) -> bool {
    matches!(
        error,
        zuse_rpc::RpcError::Closed | zuse_rpc::RpcError::Transport(_)
    ) || matches!(error, zuse_rpc::RpcError::Failed(message)
            if message == "The workspace is busy. Wait for its current operation to finish."
                // A conflict the engine names by the server's code.
                || message.starts_with("Cloud couldn't do this right now ("))
}

impl Pickers {
    pub(super) fn receive_cloud_model_error(
        &mut self,
        error: zuse_rpc::RpcError,
        cx: &mut Context<Self>,
    ) {
        self.cloud.model_waiting = preparation_catalog_error(&error);
        let error = error.to_string();
        let error = if error.contains("Sign in to access cloud workspaces") {
            "Cloud could not connect to your signed-in account. Restart GPUI or reconnect in Settings → General.".to_owned()
        } else {
            error
        };
        self.cloud.set_context_error(error.clone());
        self.cloud.model_error = Some(error.clone());
        if self.cloud.catalog.is_none() {
            self.cloud.harnesses = Loadable::Error(error);
        }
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
        let state = self.state.read(cx);
        !self.is_settings_model()
            && (self.cloud.task_binding.is_some()
                || (state.selected_chat.is_none() && state.cloud_project.is_some()))
    }

    pub(super) fn receive_cloud_models(&mut self, value: Value, cx: &mut Context<Self>) {
        self.model_menu.hover.cancel();
        match serde_json::from_value::<CloudAgentCatalog>(value) {
            Ok(mut catalog) => {
                if self.cloud.task_binding.is_some() {
                    for provider in [HarnessId::Codex, HarnessId::Grok] {
                        if self.config.harness != Some(provider) {
                            continue;
                        }
                        let name = if provider == HarnessId::Codex {
                            "codex"
                        } else {
                            "grok"
                        };
                        if catalog.providers.iter().any(|p| p.id == provider) {
                            continue;
                        }
                        if let Some(native) =
                            catalog.providers.iter().find(|p| p.id == HarnessId::Zuse)
                        {
                            let prefix = format!("cloud/{name}/");
                            let models: Vec<_> = native
                                .models
                                .iter()
                                .filter_map(|m| {
                                    let mut model = m.clone();
                                    model.id = m.id.strip_prefix(&prefix)?.into();
                                    Some(model)
                                })
                                .collect();
                            if let Some(first) = models.first() {
                                catalog.providers.push(
                                    zuse_protocol::cloud_catalog::CloudAgentModels {
                                        id: provider,
                                        name: name.into(),
                                        default_model: first.id.clone(),
                                        models,
                                    },
                                );
                            }
                        }
                    }
                }

                self.cloud.model_error = None;
                self.cloud.model_waiting = false;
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
            }
            Err(_) => {
                self.cloud.model_waiting = false;
                let message = "Cloud models are unavailable. Refresh to retry.".to_owned();
                self.cloud.model_error = Some(message.clone());
                if self.cloud.catalog.is_none() {
                    self.cloud.harnesses = Loadable::Error(message);
                }
            }
        }
        self.catalog_rev += 1;
        cx.notify();
    }

    pub(crate) fn cloud_model_ready(&self, cx: &App) -> bool {
        self.cloud_models_active(cx) && self.selection(cx).model.is_some()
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
            Loadable::Ready(_) => Some(("Choose a Cloud model before starting.".into(), true)),
            _ => None,
        }
    }

    pub(crate) fn refresh_cloud_models(&mut self, cx: &mut Context<Self>) {
        self.cloud.refresh();
        self.ensure_cloud(cx);
        cx.notify();
    }
}
