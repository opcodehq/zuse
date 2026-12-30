//! The device picker: hosted phones first, then this host's own simulators. People see
//! "Cloud" and "Local", never which company runs a hosted phone.
use super::*;

/// Hosted phones are offered here. Engines older than `cloud_phones` only list them.
pub(super) fn has_cloud(state: &State) -> bool {
    state.cloud_phones || state.devices.iter().any(|d| d.cloud)
}
/// "iOS 27". Engines append where a hosted phone runs, for apps without a Cloud section.
pub(super) fn os_label(device: &Device) -> &str {
    if device.cloud {
        device.runtime.split(" · ").next().unwrap_or_default()
    } else {
        &device.runtime
    }
}
/// Each hosted model on its newest OS, then the same models on older ones. The engine
/// lists newest first.
fn by_age(state: &State) -> (Vec<&Device>, Vec<&Device>) {
    let mut seen = std::collections::HashSet::new();
    state
        .devices
        .iter()
        .filter(|d| d.cloud)
        .partition(|d| d.booted || seen.insert((d.platform == Platform::Ios, d.name.as_str())))
}
/// What still stands between this host and its own simulators, when hosted phones keep the
/// picker open past an unfinished setup.
#[derive(Debug, PartialEq)]
struct LocalSetup {
    working: bool,
    notes: Vec<String>,
}
fn local_setup(state: &State) -> Option<LocalSetup> {
    if let Some(setup) = &state.setup {
        let agents_failed = state.agent_access && setup.agent_status == AgentStatus::Error;
        if setup.status != SetupStatus::Ready || agents_failed {
            let mut notes: Vec<_> = setup
                .requirements
                .iter()
                .filter(|r| !r.ready)
                .map(|r| r.detail.clone())
                .collect();
            if notes.is_empty() {
                notes.push(if agents_failed {
                    setup.agent_detail.clone()
                } else {
                    setup.detail.clone()
                });
            }
            let stopped = agents_failed
                || matches!(
                    setup.status,
                    SetupStatus::Disabled | SetupStatus::Error | SetupStatus::Unavailable
                );
            return Some(LocalSetup {
                working: !stopped,
                notes,
            });
        }
    }
    if state.devices.iter().any(|d| !d.cloud) {
        return None;
    }
    Some(LocalSetup {
        working: false,
        notes: state
            .requirements
            .iter()
            .filter(|r| !r.ready && Some(&r.message) != state.cloud_error.as_ref())
            .map(|r| r.message.clone())
            .collect(),
    })
}

impl SimulatorPane {
    pub(super) fn render_devices(&self, state: &State, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = Theme::of(cx).clone();
        let mut list = div()
            .id("simulator-picker")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(4.))
            .pb(px(16.))
            .flex()
            .flex_col();
        let local: Vec<_> = state.devices.iter().filter(|d| !d.cloud).collect();
        if !has_cloud(state) {
            for device in &local {
                list = list.child(self.device_row(device, cx));
            }
            for r in state.requirements.iter().filter(|r| !r.ready) {
                list = list.child(note(&theme, r.message.clone()));
            }
            if local.is_empty() && state.requirements.iter().all(|r| r.ready) {
                list = list.child(note(&theme, tr(cx, msg::native::no_devices_found_create_a_simulator_in_xcode_or_an_avd_in_android_studio_then_refresh)));
            }
            return list.into_any_element();
        }

        let (newest, older) = by_age(state);
        list = list.child(heading(
            &theme,
            tr(cx, msg::projects::projects_sidebar_cloud),
        ));
        for device in newest {
            list = list.child(self.device_row(device, cx));
        }
        if !older.is_empty() {
            list = list.child(self.disclosure(
                "simulator-older",
                tr(cx, msg::native::simulator_older_versions),
                self.older_open,
                cx,
                |this| this.older_open = !this.older_open,
            ));
            if self.older_open {
                for device in older {
                    list = list.child(self.device_row(device, cx));
                }
            }
        }
        if let Some(error) = &state.cloud_error {
            list = list.child(note(&theme, error.clone()));
        }

        list = list.child(heading(
            &theme,
            tr(cx, msg::shell::environment_location_local),
        ));
        for device in &local {
            list = list.child(self.device_row(device, cx));
        }
        if let Some(setup) = local_setup(state) {
            let label = if setup.working {
                tr(cx, msg::native::simulator_local_setting_up)
            } else {
                tr(cx, msg::native::simulator_local_set_up)
            };
            list = list.child(self.disclosure(
                "simulator-local-setup",
                label,
                self.local_open,
                cx,
                |this| this.local_open = !this.local_open,
            ));
            if self.local_open {
                for text in setup.notes {
                    list = list.child(note(&theme, text));
                }
                if !setup.working {
                    let agents = state.agent_access;
                    list = list.child(
                        self.button(
                            "simulator-local-retry",
                            "Check again",
                            cx,
                            move |this, _, cx| {
                                this.request(
                                    methods::CONFIGURE_SIMULATORS,
                                    json!({"enabled":true,"agentAccess":agents}),
                                    cx,
                                )
                            },
                        )
                        .flex_none()
                        .self_start()
                        .ml(px(32.))
                        .mt(px(6.)),
                    );
                }
            }
        }
        list.into_any_element()
    }

    fn device_row(&self, device: &Device, cx: &Context<Self>) -> gpui::AnyElement {
        let theme = Theme::of(cx);
        let id = device.id.clone();
        let os = os_label(device).to_owned();
        let opening = self.opening.as_deref() == Some(id.as_str());
        let running = device.booted && !opening;
        row(SharedString::from(format!("device-{id}")), theme)
            .aria_label(format!("Open {}, {os}", device.name))
            .child(glyph(crate::icons::SMARTPHONE, theme))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(device.name.clone()),
            )
            .when(running, |row| {
                row.child(
                    div()
                        .flex_none()
                        .size(px(6.))
                        .rounded_full()
                        .bg(theme.success),
                )
            })
            .child(
                div()
                    .flex_none()
                    .text_size(px(11.))
                    .text_color(theme.text_muted)
                    .child(if opening {
                        tr(cx, msg::simulators::status_starting)
                    } else if running {
                        tr(cx, msg::simulators::running)
                    } else {
                        os
                    }),
            )
            .when(!self.busy, |row| {
                row.on_click(cx.listener(move |this, _, _, cx| {
                    this.request(methods::OPEN_SIMULATOR, json!({"deviceId":id}), cx)
                }))
            })
            .into_any_element()
    }

    fn disclosure(
        &self,
        id: &'static str,
        label: String,
        open: bool,
        cx: &Context<Self>,
        toggle: impl Fn(&mut Self) + 'static,
    ) -> gpui::AnyElement {
        let theme = Theme::of(cx);
        row(id.into(), theme)
            .aria_label(label.clone())
            .aria_expanded(open)
            .text_color(theme.text_muted)
            .child(glyph(
                if open {
                    crate::icons::ALT_ARROW_DOWN
                } else {
                    crate::icons::ALT_ARROW_RIGHT
                },
                theme,
            ))
            .child(div().flex_1().min_w_0().truncate().child(label))
            .on_click(cx.listener(move |this, _, _, cx| {
                toggle(this);
                cx.notify();
            }))
            .into_any_element()
    }
}

fn row(id: SharedString, theme: &Theme) -> Stateful<Div> {
    let (accent, hover) = (theme.accent, theme.muted_fill());
    div()
        .id(id)
        .role(Role::Button)
        .tab_index(0)
        .on_key_down(contain_activation)
        .focus_visible(move |s| s.border_1().border_color(accent))
        .flex_none()
        .h(px(34.))
        .px(px(8.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .gap(px(10.))
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
}
fn glyph(icon: &'static str, theme: &Theme) -> impl IntoElement {
    crate::icons::icon(icon)
        .flex_none()
        .size(px(14.))
        .text_color(theme.text_muted)
}
fn heading(theme: &Theme, label: String) -> impl IntoElement {
    div()
        .flex_none()
        .pt(px(12.))
        .pb(px(4.))
        .px(px(8.))
        .text_size(px(11.))
        .text_color(theme.text_muted)
        .child(label)
}
fn note(theme: &Theme, text: String) -> impl IntoElement {
    div()
        .flex_none()
        .pl(px(32.))
        .pr(px(8.))
        .py(px(4.))
        .text_size(px(11.))
        .line_height(px(16.))
        .text_color(theme.text_muted)
        .child(SensitiveText::new(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phone(name: &str, runtime: &str) -> Device {
        Device {
            id: format!("{name}@{runtime}"),
            name: name.into(),
            platform: Platform::Ios,
            runtime: runtime.into(),
            booted: false,
            serial: None,
            cloud: true,
        }
    }

    /// A model that only exists on an older OS must stay in sight; only repeats fold away.
    #[test]
    fn only_a_models_older_versions_fold_away() {
        let state = State {
            devices: vec![
                phone("iPhone", "iOS 27 · Cloud"),
                phone("iPhone", "iOS 26 · Cloud"),
                phone("iPhone 16", "iOS 26 · Cloud"),
            ],
            ..Default::default()
        };
        let (newest, older) = by_age(&state);
        let labels = |devices: Vec<&Device>| -> Vec<String> {
            devices
                .iter()
                .map(|d| format!("{} {}", d.name, os_label(d)))
                .collect()
        };
        assert_eq!(labels(newest), ["iPhone iOS 27", "iPhone 16 iOS 26"]);
        assert_eq!(labels(older), ["iPhone iOS 26"]);
    }
}
