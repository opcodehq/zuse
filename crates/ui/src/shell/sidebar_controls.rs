//! The shared sidebar controls use the controller's General-account authority.
use super::*;
use zuse_viewport::sidebar_controls::{Event, Properties, SidebarControls};

impl Shell {
    pub(super) fn create_sidebar_controls(
        state: Entity<AppState>,
        cx: &mut Context<Self>,
    ) -> Entity<SidebarControls> {
        let controls = cx.new(SidebarControls::new);
        cx.observe(&state, |this, _, cx| this.update_sidebar_controls(cx))
            .detach();
        cx.subscribe(&controls, move |this, controls, event, cx| match event {
            Event::Cancel(id) => {
                this.sidebar_control_tasks.remove(id);
            }
            Event::CloudSettings => this.open_settings(SettingsSection::Cloud, cx),
            Event::FullUsage => this.open_usage(None, false, cx),
            Event::Call { id, method, params } => {
                let Some(engine) = state.read(cx).engine().map(|e| e.controller()) else {
                    controls.update(cx, |controls, cx| {
                        controls.receive(
                            *id,
                            Err("The account connection is unavailable.".into()),
                            cx,
                        )
                    });
                    return;
                };
                let id = *id;
                let method = *method;
                // Sign-in is browser-only; the engine needs to know this client
                // can follow its loopback redirect.
                let params = if method == zuse_rpc::methods::CLOUD_ACCOUNT_SIGN_IN {
                    engine.account_sign_in_params()
                } else {
                    params.clone()
                };
                let controls = controls.clone();
                let job = gpui_tokio::Tokio::spawn(cx, async move {
                    engine
                        .client()
                        .call_scoped(method, params)
                        .await
                        .map_err(|e| e.to_string())
                });
                let task = cx.spawn(async move |this, cx| {
                    let result = job.await.unwrap_or_else(|e| Err(e.to_string()));
                    let _ = this.update(cx, |this, cx| {
                        this.sidebar_control_tasks.remove(&id);
                        controls.update(cx, |controls, cx| controls.receive(id, result, cx));
                    });
                });
                this.sidebar_control_tasks.insert(id, task);
            }
        })
        .detach();
        controls
    }
    pub(super) fn update_sidebar_controls(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let working = self.sidebar_working_count(cx);
        let properties = Properties {
            account: state.cloud_account.clone(),
            available: state.engine().is_some(),
            target: state.effective_device_id(),
            working,
        };
        self.sidebar_controls
            .update(cx, |controls, cx| controls.set_properties(properties, cx));
    }
    pub(super) fn sidebar_working_count(&self, cx: &App) -> usize {
        // A child's state observer runs while that child is leased. Only the sidebar owner
        // aggregates connections; reading back through its parent would re-enter the child.
        let restrict_device = self.sidebar_owner.is_some() || !self.computers.remote().is_empty();
        let states = if self.sidebar_owner.is_some() {
            vec![self.state.clone()]
        } else {
            self.computer_sources(cx)
                .into_iter()
                .map(|source| source.state)
                .collect()
        };
        states
            .into_iter()
            .map(|state| {
                let state = state.read(cx);
                state
                    .sidebar_chats(Utc::now(), None)
                    .into_iter()
                    .filter(|(status, chat)| {
                        *status == zuse_protocol::ChatIndicator::Working
                            && (!restrict_device
                                || state
                                    .local_device_id
                                    .as_deref()
                                    .is_none_or(|id| id == chat.device_id))
                    })
                    .count()
            })
            .sum()
    }
}
