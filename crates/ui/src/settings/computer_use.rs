//! Native computer setup. Its one switch covers every chat on this computer.
use crate::{settings::widgets, state::AppState, theme::Theme};
use gpui::{
    AnyElement, Context, Entity, Render, SharedString, Subscription, Task, Window, div, prelude::*,
    px,
};
use serde_json::json;
use std::time::{Duration, Instant};
use zuse_protocol::{desktop::SetupStatus, methods};

pub struct ComputerUsePage {
    state: Entity<AppState>,
    status: Option<SetupStatus>,
    busy: bool,
    error: Option<String>,
    task: Option<Task<()>>,
    setup: Option<Task<()>>,
    choosing: Option<Task<()>>,
    visible: bool,
    advanced: bool,
    _observe: Subscription,
}
impl ComputerUsePage {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&state, |_, _, cx| cx.notify());
        Self {
            state,
            status: None,
            busy: false,
            error: None,
            task: None,
            setup: None,
            choosing: None,
            visible: false,
            advanced: false,
            _observe: observe,
        }
    }
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        if visible {
            self.request(methods::COMPUTER_USE_STATUS, json!({}), cx);
        } else {
            self.setup = None;
            self.choosing = None;
        }
    }
    fn request(
        &mut self,
        method: &'static str,
        mut params: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        let state = self.state.read(cx);
        let Some(engine) = state.engine().map(|e| e.controller()) else {
            return;
        };
        params["targetDeviceId"] = json!(state.local_device_id);
        self.busy = true;
        self.error = None;
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = if method == methods::COMPUTER_USE_STATUS {
                engine.client().call_scoped(method, params).await
            } else {
                engine.client().call(method, params).await
            };
            let _ = this.update(cx, |page, cx| {
                page.busy = false;
                match result {
                    Ok(value) => match serde_json::from_value(value) {
                        Ok(status) => page.status = Some(status),
                        Err(error) => page.error = Some(error.to_string()),
                    },
                    Err(error) => page.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    fn toggle_enabled(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        // The permission check only runs while on, so this turns it off.
        self.setup = None;
        if !self.status.as_ref().is_some_and(|s| s.configured) {
            self.choose_runtime(cx);
        } else {
            let enabled = !self.status.as_ref().is_some_and(|s| s.enabled);
            self.request(methods::COMPUTER_USE_SETUP, json!({"enabled":enabled}), cx);
        }
    }
    fn activate_control(&mut self, id: &str, cx: &mut Context<Self>) {
        if id == "computer-advanced" {
            self.advanced = !self.advanced;
            cx.notify();
            return;
        }
        if id == "computer-setup-cancel" {
            self.setup = None;
            cx.notify();
            return;
        }
        if self.busy || self.setup.is_some() {
            return;
        }
        match id {
            "computer-runtime-choose" => self.choose_runtime(cx),
            "computer-runtime-install" => self.request(
                methods::COMPUTER_USE_SETUP,
                json!({"enabled":true,"install":true}),
                cx,
            ),
            "computer-setup-start" if self.status.as_ref().is_some_and(|s| s.enabled) => {
                self.start_setup(cx)
            }
            "computer-setup-refresh" => self.request(methods::COMPUTER_USE_STATUS, json!({}), cx),
            _ => {}
        }
    }
    fn choose_runtime(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.setup.is_some() {
            return;
        }
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose the computer-use executable".into()),
        });
        self.choosing = Some(cx.spawn(async move |this, cx| {
            let result = receiver.await;
            let _ = this.update(cx, |page, cx| {
                if let Ok(Ok(Some(paths))) = result {
                    if let Some(path) = paths.first() {
                        page.request(
                            methods::COMPUTER_USE_SETUP,
                            json!({"executable":path,"enabled":true}),
                            cx,
                        );
                    }
                }
            });
        }));
    }
    fn start_setup(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.setup.is_some() {
            return;
        }
        let state = self.state.read(cx);
        let Some(engine) = state.engine().map(|e| e.controller()) else {
            return;
        };
        let target = state.local_device_id.clone();
        self.error = None;
        self.setup = Some(cx.spawn(async move |this, cx| {
            let started = Instant::now();
            let mut requested = None;
            loop {
                let result = engine.client().call_scoped(methods::COMPUTER_USE_STATUS, json!({"targetDeviceId":target})).await;
                let status = match result.and_then(|v| serde_json::from_value::<SetupStatus>(v).map_err(|e| zuse_rpc::RpcError::Failed(e.to_string()))) {
                    Ok(status) => status,
                    Err(error) => {
                        let _ = this.update(cx, |page, cx| { page.error = Some(error.to_string()); page.setup = None; cx.notify(); });
                        return;
                    }
                };
                let listener_starting = status.platform == "macos" && status.error.as_deref().is_some_and(|e| e.starts_with("Permissions are granted"));
                let done = status.ready || !status.enabled || (status.error.is_some() && !listener_starting);
                let next = status.permissions.iter().find(|p| !p.granted).and_then(|p| match p.name.as_str() {
                    "Accessibility" => Some("accessibility"), "Screen Recording" => Some("capture"), "Input Monitoring" => Some("input"), _ => None,
                });
                let alive = this.update(cx, |page, cx| { page.status = Some(status); if done { page.setup = None; } cx.notify(); }).is_ok();
                if !alive || done { return; }
                if started.elapsed() > Duration::from_secs(300) || (next.is_none() && !listener_starting) {
                    let _ = this.update(cx, |page, cx| { page.error = Some("Setup paused. Check the runtime and permissions, then choose Set up again.".into()); page.setup = None; cx.notify(); });
                    return;
                }
                if next != requested {
                    let result = engine.client().call(methods::COMPUTER_USE_PERMISSION, json!({"targetDeviceId":target,"kind":next})).await;
                    if let Err(error) = result {
                        let _ = this.update(cx, |page, cx| { page.error = Some(error.to_string()); page.setup = None; cx.notify(); });
                        return;
                    }
                    requested = next;
                }
                cx.background_executor().timer(Duration::from_secs(2)).await;
            }
        }));
        cx.notify();
    }
}

/// One settings action. Click, keyboard and accessibility activation all go
/// through [`ComputerUsePage::activate_control`].
fn button(
    cx: &Context<ComputerUsePage>,
    theme: &Theme,
    tone: widgets::ActionTone,
    id: &'static str,
    label: &'static str,
    enabled: bool,
) -> gpui::Stateful<gpui::Div> {
    let action = cx.entity().downgrade();
    widgets::text_action(theme, tone, label)
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(label)
        .when(!enabled, |el| {
            el.aria_description("Unavailable while setup is running or computer use is off")
        })
        .tab_index(if enabled { 0 } else { -1 })
        .focus_visible(|style| style.border_1().border_color(theme.accent))
        .when(!enabled, |el| el.opacity(0.45).cursor_default())
        .on_click(cx.listener(move |page, _, _, cx| {
            if enabled {
                page.activate_control(id, cx);
            }
        }))
        .on_key_down(cx.listener(move |page, event: &gpui::KeyDownEvent, _, cx| {
            if enabled && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                page.activate_control(id, cx);
                cx.stop_propagation();
            }
        }))
        .on_a11y_action(gpui::AccessibleAction::Click, move |_, _, cx| {
            if enabled {
                let _ = action.update(cx, |page, cx| page.activate_control(id, cx));
            }
        })
}

/// A card row: the shared title/description copy on the left, `control` on the right.
fn row(
    theme: &Theme,
    first: bool,
    title: &str,
    description: &str,
    control: Option<AnyElement>,
) -> gpui::Div {
    widgets::card_row(theme, first)
        .gap(px(20.))
        .child(widgets::row_copy(theme, title, description))
        .when_some(control, |row, control| row.child(control))
}

impl Render for ComputerUsePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use widgets::ActionTone::{Filled, Quiet, Solid};
        let theme = Theme::of(cx).for_settings_surface();
        let status = self.status.clone().unwrap_or_default();
        let checking = self.setup.is_some();
        let available = !self.busy && !checking;

        let toggle_action = cx.entity().downgrade();
        let toggle = widgets::toggle_switch(&theme, status.enabled, "computer-use-enabled")
            .id("computer-use-enabled")
            .role(gpui::Role::Switch)
            .aria_label("Enable computer use on this computer")
            .tab_index(0)
            .cursor_pointer()
            .focus_visible(|style| style.border_1().border_color(theme.accent))
            .aria_toggled(if status.enabled {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .on_click(cx.listener(|page, _, _, cx| page.toggle_enabled(cx)))
            .on_key_down(cx.listener(|page, event: &gpui::KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    page.toggle_enabled(cx);
                    cx.stop_propagation();
                }
            }))
            .on_a11y_action(gpui::AccessibleAction::Click, move |_, _, cx| {
                let _ = toggle_action.update(cx, |page, cx| page.toggle_enabled(cx));
            });

        // One status line with at most the one action that moves setup forward.
        let error = self.error.clone().or(status.error.clone());
        let missing: Vec<&str> = status
            .permissions
            .iter()
            .filter(|p| !p.granted)
            .map(|p| p.name.as_str())
            .collect();
        let mac = status.platform == "macos";
        let check = ("computer-setup-refresh", "Check again", Filled);
        let line = if let Some(error) = error.filter(|_| !checking) {
            Some((theme.danger, "Needs attention", error, Some(check)))
        } else if self.status.is_none() {
            self.busy.then(|| {
                let copy = "Looking for the runtime on this computer.".to_owned();
                (theme.text_muted, "Checking…", copy, None)
            })
        } else if checking {
            Some((
                theme.warning,
                "Waiting for access",
                match missing.first() {
                    Some(name) => format!("Allow {name} in System Settings."),
                    None => "Starting the helper.".to_owned(),
                },
                Some(("computer-setup-cancel", "Stop", Filled)),
            ))
        } else if !status.configured {
            Some((
                theme.warning,
                "Runtime not found",
                "Choose the computer use program installed on this computer.".to_owned(),
                Some(("computer-runtime-choose", "Choose…", Filled)),
            ))
        } else if !status.enabled {
            None
        } else if status.ready {
            let copy = if mac {
                "Press Escape any time to pause the agent’s input."
            } else {
                "Agents can use desktop apps on this computer."
            };
            Some((theme.success, "Ready", copy.to_owned(), None))
        } else if missing.is_empty() {
            let copy = "The runtime isn’t ready yet.".to_owned();
            Some((theme.warning, "Setup needed", copy, Some(check)))
        } else {
            Some((
                theme.warning,
                "Setup needed",
                format!("Missing: {}.", missing.join(", ")),
                Some(if mac {
                    ("computer-setup-start", "Set up", Solid)
                } else {
                    check
                }),
            ))
        };
        let status_row = line.map(|(color, title, copy, action)| {
            widgets::card_row(&theme, false)
                .gap(px(20.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(div().flex_none().size(px(7.)).rounded_full().bg(color))
                                .child(widgets::row_title(&theme, title)),
                        )
                        .child(
                            div()
                                .text_size(crate::typography::ui_rems(
                                    widgets::ROW_DESCRIPTION_SIZE,
                                ))
                                .line_height(crate::typography::ui_rems(16.))
                                .text_color(theme.text_muted)
                                .child(SharedString::from(copy)),
                        ),
                )
                .when_some(action, |row, (id, label, tone)| {
                    let enabled = available || id == "computer-setup-cancel";
                    row.child(button(cx, &theme, tone, id, label, enabled).flex_none())
                })
        });

        // Details stay folded: each permission, then the program behind it.
        let advanced_toggle = button(
            cx,
            &theme,
            Quiet,
            "computer-advanced",
            if self.advanced { "Hide" } else { "Show" },
            true,
        );
        let advanced = (self.advanced && status.configured).then(|| {
            let mut card = widgets::section_card(&theme).mt_0();
            let mut first = true;
            if status.enabled {
                for permission in &status.permissions {
                    let badge = if permission.granted {
                        widgets::badge_active(&theme, "Granted")
                    } else {
                        widgets::badge(&theme, "Required")
                    };
                    card = card.child(row(
                        &theme,
                        first,
                        &permission.name,
                        &permission.description,
                        Some(badge.into_any_element()),
                    ));
                    first = false;
                }
            }
            let mut actions = div().flex_none().flex().items_center().gap(px(6.));
            if status.enabled {
                let id = "computer-runtime-install";
                actions = actions.child(button(cx, &theme, Quiet, id, "Repair", available));
            }
            let id = "computer-runtime-choose";
            actions = actions.child(button(cx, &theme, Filled, id, "Change…", available));
            card.child(row(
                &theme,
                first,
                "Runtime",
                status.executable.as_deref().unwrap_or_default(),
                Some(actions.into_any_element()),
            ))
        });

        div()
            .id("computer-use-settings")
            .size_full()
            .overflow_y_scroll()
            .child(
                widgets::settings_page_column(window)
                    .child(widgets::section_title(
                        &theme,
                        "Computer use",
                        "Let agents see and use desktop apps on this computer.",
                    ))
                    .child(
                        widgets::section_stack()
                            .child(
                                widgets::group(&theme, "This computer", "").child(
                                    widgets::section_card(&theme)
                                        .mt_0()
                                        .child(row(
                                            &theme,
                                            true,
                                            "Allow computer use",
                                            "Applies to all chats on this computer.",
                                            Some(toggle.into_any_element()),
                                        ))
                                        .children(status_row),
                                ),
                            )
                            .when(status.configured, |el| {
                                el.child(
                                    widgets::group_with_action(
                                        &theme,
                                        "Advanced",
                                        "",
                                        Some(advanced_toggle.into_any_element()),
                                    )
                                    .children(advanced),
                                )
                            }),
                    ),
            )
    }
}
