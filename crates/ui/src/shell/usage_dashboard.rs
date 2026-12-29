//! Recorded token usage for the main pane and Settings.
use super::*;
use zuse_viewport::usage_dashboard::{Computer, Event, Project, Properties, UsageDashboard};

impl Shell {
    pub(super) fn open_usage(
        &mut self,
        project: Option<String>,
        project_scope: bool,
        cx: &mut Context<Self>,
    ) {
        let project = project.or_else(|| self.state.read(cx).selected_space.clone());
        self.enter_usage(project.clone(), project_scope, cx);
        self.nav.push(NavEntry::Usage {
            project,
            project_scope,
        });
        self.close_space_menu(cx);
        cx.notify();
    }
    pub(super) fn enter_usage(
        &mut self,
        project: Option<String>,
        project_scope: bool,
        cx: &mut Context<Self>,
    ) {
        self.command_palette = None;
        self.set_voice_stage_open(false, cx);
        self.usage_project = project;
        self.usage_project_scope = project_scope;
        self.usage_pending = true;
        self.set_route(Route::Usage, cx);
    }
    fn usage_properties(&self, embedded: bool, cx: &App) -> Properties {
        let state = self.state.read(cx);
        let project = if embedded {
            state.selected_space_row()
        } else {
            self.usage_project
                .as_ref()
                .and_then(|id| state.spaces.iter().find(|s| &s.id == id))
        };
        let account = state.cloud_account();
        let account = account.as_deref();
        Properties {
            available: state.engine().is_some(),
            owner: serde_json::json!([
                account.map(|a| &a["user"]["id"]),
                account.map(|a| &a["orgId"])
            ])
            .to_string(),
            computers: self.usage_computers(project, cx),
            interns: if state.interns_enabled(cx) {
                state.interns.iter().map(Into::into).collect()
            } else {
                Vec::new()
            },
            project: project.map(|s| Project {
                id: s.id.clone(),
                label: s.display_name().to_owned(),
            }),
        }
    }
    /// The computers whose usage is shown: this one, the account's other
    /// computers, and paired ones only this app is connected to. Cloud
    /// computers have their own view.
    pub(super) fn usage_computers(
        &self,
        project: Option<&zuse_protocol::Space>,
        cx: &App,
    ) -> Vec<Computer> {
        let state = self.state.read(cx);
        let key = project.map(zuse_protocol::view::project_key);
        let project_on = |spaces: &[zuse_protocol::Space], device: &str| {
            spaces
                .iter()
                .find(|space| {
                    space.device_id == device
                        && Some(zuse_protocol::view::project_key(space)) == key
                })
                .map(|space| space.id.clone())
        };
        let own = state.local_device_id.clone().unwrap_or_default();
        let mut computers = vec![Computer {
            label: state
                .device_name(&own)
                .unwrap_or("This computer")
                .to_owned(),
            online: true,
            project: project_on(&state.spaces, &own),
            id: own,
        }];
        let now = chrono::Utc::now();
        for connection in self.computers.iter().skip(1).filter(|c| !c.removed) {
            // Until its engine has answered there is no telling which it is.
            let Some(id) = connection.verified_device(cx) else {
                continue;
            };
            if computers.iter().any(|known| known.id == id) {
                continue;
            }
            computers.push(Computer {
                id: id.to_owned(),
                label: connection.label.clone(),
                online: connection.health(cx) == crate::computers::Health::Connected
                    || (state.devices.iter().any(|device| device.id == id)
                        && state.device_online(id, now)),
                project: project_on(&connection.client.read(cx).spaces, id),
            });
        }
        for device in &state.devices {
            // Phones record no usage.
            if device.id.starts_with(crate::computers::CLOUD_PREFIX)
                || matches!(device.platform.as_str(), "ios" | "ipados" | "android")
                || computers.iter().any(|known| known.id == device.id)
            {
                continue;
            }
            computers.push(Computer {
                id: device.id.clone(),
                label: device.name.clone(),
                online: state.device_online(&device.id, now),
                project: project_on(&state.spaces, &device.id),
            });
        }
        computers[1..].sort_by_key(|computer| computer.label.to_lowercase());
        computers
    }
    /// The engine of [`Self::usage_controller`], for one request.
    pub(super) fn usage_engine(
        &self,
        computer: Option<&str>,
        cx: &App,
    ) -> Option<crate::state::EngineHandle> {
        let controller = self.usage_controller(computer, cx)?;
        Some(controller.engine())
    }
    /// Who to ask about a computer's usage. One this app is connected to
    /// answers itself; this computer's engine reaches the account's others.
    pub(super) fn usage_controller(
        &self,
        computer: Option<&str>,
        cx: &App,
    ) -> Option<crate::state::Controller> {
        computer
            .and_then(|id| self.computers.get(id, cx))
            .filter(|c| c.health(cx) == crate::computers::Health::Connected)
            .and_then(|c| c.client.read(cx).controller())
            .or_else(|| crate::computers::local_controller(cx))
    }
    pub(super) fn hide_usage_dashboard(&self, cx: &mut Context<Self>) {
        if let Some(dashboard) = &self.usage_dashboard
            && dashboard.read(cx).visible()
        {
            dashboard.update(cx, |dashboard, cx| dashboard.hide(cx));
        }
    }
    pub(super) fn usage_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.usage_dashboard.is_none() {
            let dashboard = cx.new(|cx| UsageDashboard::new(window, cx));
            cx.subscribe(&dashboard, |this, dashboard, event, cx| match event {
                Event::ScopeChanged(project_scope) => {
                    if this.route != Route::Usage {
                        return;
                    }
                    this.usage_project_scope = *project_scope;
                    if matches!(this.nav.current(), NavEntry::Usage { .. }) {
                        this.nav.replace(NavEntry::Usage {
                            project: this.usage_project.clone(),
                            project_scope: *project_scope,
                        });
                    }
                }
                Event::Close => {
                    this.set_route(Route::Chat, cx);
                    this.focus_composer(cx);
                    this.nav.push(NavEntry::Chat(
                        this.state
                            .read(cx)
                            .selected_chat
                            .clone()
                            .unwrap_or_default(),
                    ));
                    cx.notify();
                }
                Event::Cancel(id) => {
                    this.usage_tasks.remove(id);
                }
                Event::Call {
                    id,
                    computer,
                    method,
                    params,
                } => {
                    let Some(engine) = this.usage_engine(computer.as_deref(), cx) else {
                        dashboard.update(cx, |dashboard, cx| {
                            dashboard.receive(
                                *id,
                                Err("Computer unavailable. Reconnect and refresh usage.".into()),
                                cx,
                            )
                        });
                        return;
                    };
                    let id = *id;
                    let method = *method;
                    let params = params.clone();
                    let dashboard = dashboard.clone();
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
                            this.usage_tasks.remove(&id);
                            dashboard.update(cx, |dashboard, cx| dashboard.receive(id, result, cx));
                        });
                    });
                    this.usage_tasks.insert(id, task);
                }
            })
            .detach();
            self.usage_dashboard = Some(dashboard);
        }
        let dashboard = self.usage_dashboard.clone().unwrap();
        let embedded = self.route == Route::Settings(SettingsSection::Usage);
        let properties = self.usage_properties(embedded, cx);
        let (was_embedded, visible) = dashboard.read_with(cx, |dashboard, _| {
            (dashboard.embedded(), dashboard.visible())
        });
        let reopen = !embedded && std::mem::take(&mut self.usage_pending);
        let open = !visible || was_embedded != embedded || reopen;
        let project_scope = !embedded && self.usage_project_scope;
        dashboard.update(cx, |dashboard, cx| {
            dashboard.set_embedded(embedded, cx);
            if open {
                dashboard.open(properties, project_scope, cx);
            } else {
                dashboard.set_properties(properties, cx);
            }
        });
        if open && !embedded {
            window.focus(&self.unfocused, cx);
        }
        dashboard.into_any_element()
    }
}
