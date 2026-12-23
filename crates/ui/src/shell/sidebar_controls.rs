//! The shared sidebar controls use the controller's General-account authority.
use super::*;
use zuse_viewport::sidebar_controls::{Event, Properties, SidebarControls};

impl Shell {
    pub(super) fn create_sidebar_controls(
        state: Entity<AppState>,
        stacked: bool,
        cx: &mut Context<Self>,
    ) -> Entity<SidebarControls> {
        let controls = cx.new(|cx| {
            let controls = SidebarControls::new(cx);
            if stacked {
                controls.stacked()
            } else {
                controls
            }
        });
        cx.observe(&state, |this, _, cx| this.update_sidebar_controls(cx))
            .detach();
        cx.subscribe(&controls, move |this, controls, event, cx| match event {
            Event::Cancel(id) => {
                this.sidebar_control_tasks.remove(id);
            }
            Event::CloudSettings => this.open_settings(SettingsSection::Billing, cx),
            Event::FullUsage => this.open_usage(None, false, cx),
            Event::Call { id, method, params } => {
                let home =
                    crate::computers::this_computer_state(cx).unwrap_or_else(|| this.state.clone());
                // While a switch attaches, the call waits for its engine.
                let engine = home.update(cx, |state, _| state.engine_when_ready());
                let id = *id;
                let method = *method;
                let params = params.clone();
                let controls = controls.clone();
                let job = gpui_tokio::Tokio::spawn(cx, async move {
                    let engine = engine
                        .await
                        .map_err(|_| "The account connection is unavailable.".to_owned())?;
                    // Sign-in is browser-only; the engine needs to know this
                    // client can follow its loopback redirect.
                    let params = if method == zuse_rpc::methods::CLOUD_ACCOUNT_SIGN_IN {
                        engine.account_sign_in_params()
                    } else {
                        params
                    };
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
        let subscribed = match state.cloud_access() {
            crate::state::CloudAccess::Subscribed => Some(true),
            crate::state::CloudAccess::SignedIn => Some(false),
            _ => None,
        };
        let properties = Properties {
            account: state.cloud_account().map(|status| (*status).clone()),
            available: state.engine().is_some() || state.replacing_foreground(),
            target: state.effective_device_id(),
            working,
        };
        self.sidebar_controls.update(cx, |controls, cx| {
            controls.set_properties(properties, cx);
            controls.sync_subscribed(subscribed, cx);
        });
    }
    pub(super) fn sidebar_working_count(&self, cx: &App) -> usize {
        let restrict_device = !self.computers.remote().is_empty();
        let states: Vec<_> = self
            .computer_sources(cx)
            .into_iter()
            .map(|source| source.data.client(cx))
            .collect();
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
