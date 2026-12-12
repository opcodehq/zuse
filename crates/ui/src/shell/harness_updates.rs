//! Agent-update notification in the workspace sidebar.
use super::*;
use crate::tooltip::TooltipExt;
use zuse_protocol::{
    HarnessId, HarnessUpdateFailure, HarnessUpdatePhase as Phase, HarnessUpdateStatus,
    HarnessUpdateStep,
};

pub(super) fn versionless_notification_key(device: &str, harness: HarnessId) -> String {
    format!("{device}:{harness:?}:versionless")
}

pub(super) fn notification_key(device: &str, status: &HarnessUpdateStatus) -> Option<String> {
    if status.phase != Phase::Available {
        return None;
    }
    Some(match status.latest_version.as_deref() {
        Some(version) => format!("{device}:{:?}:{version}", status.harness),
        None => versionless_notification_key(device, status.harness),
    })
}

fn dismissal_key(device: &str, status: &HarnessUpdateStatus) -> String {
    match status.latest_version.as_deref() {
        Some(version) => format!("{device}:{:?}:{version}", status.harness),
        None => versionless_notification_key(device, status.harness),
    }
}

const MARK_SIZE: f32 = 16.0;
const MARK_STEP: f32 = 8.0;
const MAX_MARKS: usize = 2;
const MAX_LIST_HEIGHT: f32 = 156.0;
const UPDATE_TOOLTIP_WIDTH: f32 = 224.0;

#[derive(Default)]
pub(super) struct DeviceUpdates {
    online: bool,
    connected: bool,
    statuses: Vec<HarnessUpdateStatus>,
    applying: std::collections::HashSet<HarnessId>,
    watch: Option<Task<()>>,
}

#[derive(Clone)]
struct UpdateRow {
    device_id: String,
    device_name: String,
    connected: bool,
    applying: bool,
    status: HarnessUpdateStatus,
}

// Reconcile presence without throwing away a disconnected device's last known
// updates. Removed/unsupported devices leave the inventory entirely.
fn reconcile_devices(
    devices: &mut std::collections::BTreeMap<String, DeviceUpdates>,
    desired: &std::collections::BTreeMap<String, bool>,
) -> Vec<String> {
    devices.retain(|id, _| desired.contains_key(id));
    let mut start = Vec::new();
    for (id, online) in desired {
        let updates = devices.entry(id.clone()).or_default();
        updates.online = *online;
        if !online {
            updates.watch = None;
            updates.connected = false;
        } else if updates.watch.is_none() {
            start.push(id.clone());
        }
    }
    start
}

fn visible_rows(
    devices: &std::collections::BTreeMap<String, DeviceUpdates>,
    device_name: impl Fn(&str) -> String,
) -> Vec<UpdateRow> {
    devices
        .iter()
        .flat_map(|(id, updates)| {
            let name = device_name(id);
            updates
                .statuses
                .iter()
                .filter(|status| status.show_update_notice())
                .map(move |status| UpdateRow {
                    device_id: id.clone(),
                    device_name: name.clone(),
                    connected: updates.online && updates.connected,
                    applying: updates.applying.contains(&status.harness),
                    status: status.clone(),
                })
        })
        .collect()
}

fn active(status: &HarnessUpdateStatus) -> bool {
    matches!(
        status.phase,
        Phase::WaitingForIdle
            | Phase::Preparing
            | Phase::Downloading
            | Phase::Installing
            | Phase::Verifying
    )
}

fn action(status: &HarnessUpdateStatus) -> Option<(&'static str, Option<&'static str>)> {
    match status.phase {
        Phase::Available if status.can_apply => {
            Some(("Update", Some(methods::APPLY_HARNESS_UPDATE)))
        }
        Phase::Available => Some(("View steps", None)),
        Phase::WaitingForIdle | Phase::Preparing | Phase::Downloading => {
            Some(("Cancel", Some(methods::CANCEL_HARNESS_UPDATE)))
        }
        Phase::Failed => Some(("Retry", Some(methods::CHECK_HARNESS_UPDATES))),
        _ => None,
    }
}

fn bulk_targets(rows: &[UpdateRow]) -> Vec<(String, HarnessId)> {
    rows.iter()
        .filter(|row| {
            row.connected
                && !row.applying
                && row.status.phase == Phase::Available
                && row.status.can_apply
        })
        .map(|row| (row.device_id.clone(), row.status.harness))
        .collect()
}

fn detail(status: &HarnessUpdateStatus) -> String {
    match status.phase {
        Phase::Available => match (&status.installed_version, &status.latest_version) {
            (Some(installed), Some(latest)) => format!("{installed} → {latest}"),
            (_, Some(latest)) => format!("Version {latest} available"),
            _ => "Update available".into(),
        },
        Phase::WaitingForIdle => "Waiting for the current run".into(),
        Phase::Preparing => progress_message(status).unwrap_or_else(|| "Preparing update…".into()),
        Phase::Downloading => status
            .progress
            .as_ref()
            .and_then(|p| p.message.clone())
            .unwrap_or_else(|| "Downloading…".into()),
        // The engine names a quiet retry or a wait for another Zuse here.
        Phase::Installing => progress_message(status).unwrap_or_else(|| "Installing…".into()),
        Phase::Verifying => "Verifying installation…".into(),
        Phase::Updated => status
            .installed_version
            .as_ref()
            .map(|v| format!("Updated to {v}"))
            .unwrap_or_else(|| "Updated".into()),
        Phase::Failed => status
            .error
            .as_ref()
            .map(|e| e.message.clone())
            .unwrap_or_else(|| "Couldn’t check for updates".into()),
        _ => "Checking for updates…".into(),
    }
}

fn progress_message(status: &HarnessUpdateStatus) -> Option<String> {
    status.progress.as_ref().and_then(|p| p.message.clone())
}

/// One toast per device and agent, so a later success can close it.
fn failure_toast_key(device: &str, harness: HarnessId) -> String {
    format!("agent-update:{device}:{harness:?}")
}

struct FailureToast {
    title: SharedString,
    description: Option<SharedString>,
    details: String,
}

/// Build the visible heading and guidance alongside the clipboard diagnostics.
fn failure_toast(
    device: &str,
    device_name: &str,
    harness: HarnessId,
    step: HarnessUpdateStep,
    error: &str,
) -> FailureToast {
    let name = crate::pickers::harness_display_name(harness);
    let failure = HarnessUpdateFailure::from_raw(step, error, true);
    let (headline, action) = match step {
        HarnessUpdateStep::Install => (format!("{name} update didn’t finish"), "update"),
        HarnessUpdateStep::Check => (format!("{name} update check failed"), "update check"),
    };
    // A generic failure line would only repeat the headline.
    let description = (!failure.is_generic()).then(|| failure.message.into());
    let details = format!(
        "{name} {action} on {device_name} ({device})\nReason: {:?}\n\n{}",
        failure.code,
        failure.details.as_deref().unwrap_or(error)
    );
    FailureToast {
        title: headline.into(),
        description,
        details,
    }
}

/// Older engines don't say which step failed; their failures keep the "check
/// failed" title older apps gave every failure.
fn failure_label(status: &HarnessUpdateStatus) -> &'static str {
    match status.error.as_ref().map(|error| error.step) {
        Some(HarnessUpdateStep::Install) => "Update failed",
        _ => "Check failed",
    }
}

fn mark_stack(statuses: &[UpdateRow], theme: &Theme) -> gpui::Div {
    // Use the same registry order as the list. A phase change must not
    // reshuffle the overlapping brand marks.
    let count = statuses.len().min(MAX_MARKS);
    let width = MARK_SIZE + MARK_STEP * count.saturating_sub(1) as f32;
    div()
        .relative()
        .flex_none()
        .w(px(width))
        .h(px(MARK_SIZE))
        .children(
            statuses
                .iter()
                .take(MAX_MARKS)
                .enumerate()
                .rev()
                .map(|(index, row)| {
                    let status = &row.status;
                    let (mark, tint) = crate::pickers::harness_brand_icon(status.harness);
                    crate::frost::layered(
                        div()
                            .absolute()
                            .left(px(index as f32 * MARK_STEP))
                            .top_0()
                            .size(px(MARK_SIZE))
                            .rounded_full()
                            .when(count > 1, |el| {
                                el.bg(popover::surface_bg(theme))
                                    .border_1()
                                    .border_color(theme.border)
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icons::brand_icon(
                                mark,
                                if count > 1 { 12.0 } else { MARK_SIZE },
                                tint.unwrap_or(theme.text_muted),
                            )),
                    )
                }),
        )
}

fn update_status_text(row: &UpdateRow) -> String {
    if row.connected {
        detail(&row.status)
    } else {
        "Disconnected · reconnect to update".into()
    }
}

/// The full explanation behind a row's compact status line.
fn guidance(row: &UpdateRow) -> String {
    row.status
        .error
        .as_ref()
        .map(|error| error.message.clone())
        .or_else(|| row.status.manual_command.clone())
        .unwrap_or_else(|| update_status_text(row))
}

fn update_detail(row: &UpdateRow, theme: &Theme) -> gpui::Div {
    let failed = row.connected && row.status.phase == Phase::Failed;
    let text = if failed {
        failure_label(&row.status).into()
    } else {
        update_status_text(row)
    };
    div()
        .flex()
        .items_center()
        .gap(px(4.0))
        .text_size(crate::typography::text_xs())
        .line_height(crate::typography::ui_rems(15.0))
        .text_color(theme.text_muted)
        .when(failed, |el| {
            el.child(
                icon(icons::DANGER_TRIANGLE)
                    .size(px(11.0))
                    .flex_none()
                    .text_color(theme.danger),
            )
        })
        .child(div().min_w_0().truncate().child(text))
}

#[derive(Clone)]
struct UpdateTooltip {
    agent: &'static str,
    detail: SharedString,
    device: SharedString,
}

impl UpdateTooltip {
    fn attach<E: TooltipExt + Styled>(element: E, row: &UpdateRow) -> E {
        let tooltip = Self {
            agent: crate::pickers::harness_display_name(row.status.harness),
            detail: guidance(row).into(),
            device: row.device_name.clone().into(),
        };
        element
            .relative()
            .anchored_tooltip(
                crate::tooltip::Placement::Right {
                    width: UPDATE_TOOLTIP_WIDTH,
                },
                move |_, cx| cx.new(|_| tooltip.clone()).into(),
            )
            .tooltip_show_delay(crate::tooltip::CARD_DELAY)
    }
}

impl Render for UpdateTooltip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx);
        crate::tooltip::frost(
            crate::tooltip::card(theme)
                .debug_selector(|| "harness-update-tooltip".into())
                .w(px(UPDATE_TOOLTIP_WIDTH))
                .child(
                    div()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(self.agent),
                )
                .child(
                    div()
                        .text_color(theme.text_muted)
                        .child(self.detail.clone()),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme.text_faint)
                        .truncate()
                        .child(self.device.clone()),
                ),
        )
    }
}

fn notification_action(
    id: impl Into<gpui::ElementId>,
    theme: &Theme,
    primary: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .min_h(crate::typography::ui_rems(22.0))
        .px(px(7.0))
        .flex_none()
        .rounded(px(6.0))
        .border_1()
        .border_color(gpui::transparent_black())
        .flex()
        .items_center()
        .justify_center()
        .whitespace_nowrap()
        .text_size(crate::typography::text_xs())
        .font_weight(gpui::FontWeight::MEDIUM)
        .bg(if primary {
            theme.text
        } else {
            theme.element_hover
        })
        .text_color(if primary { theme.on_solid } else { theme.text })
        .role(gpui::Role::Button)
}

impl Shell {
    pub(super) fn set_harness_updates_expanded(&mut self, expanded: bool, cx: &mut Context<Self>) {
        if self.harness_update_menu.is_open() == expanded {
            return;
        }
        if expanded {
            self.harness_update_scroll.reset();
            self.harness_update_menu.open(());
        } else if self.harness_update_menu.begin_close() {
            popover::reap_popup(cx, |shell| &mut shell.harness_update_menu);
        }
        cx.notify();
    }

    pub(super) fn open_device_providers(
        &mut self,
        device: String,
        provider: Option<HarnessId>,
        cx: &mut Context<Self>,
    ) {
        let target = (self.state.read(cx).local_device_id.as_deref() != Some(device.as_str()))
            .then_some(device);
        self.set_harness_updates_expanded(false, cx);
        self.open_settings(SettingsSection::Harnesses, cx);
        let page = cx.new(|cx| HarnessesPage::new(self.state.clone(), cx));
        page.update(cx, |page, cx| {
            page.set_target_device(target, cx);
            if let Some(provider) = provider {
                page.select_provider(provider, cx);
            }
        });
        self.harnesses_page = Some(page);
    }

    /// The compact status line. A failed row's label is also a keyboard
    /// control that expands the pointer tooltip's guidance inline.
    fn render_harness_update_detail(
        &self,
        row: &UpdateRow,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let detail = update_detail(row, theme);
        if !(row.connected && row.status.phase == Phase::Failed) {
            return detail.into_any_element();
        }
        let key = (row.device_id.clone(), row.status.harness);
        let open = self.harness_update_details.as_ref() == Some(&key);
        let id = format!(
            "harness-update-details-{}-{:?}",
            row.device_id, row.status.harness
        );
        let accent = theme.accent;
        let keyboard_key = key.clone();
        let toggle = detail
            .id(SharedString::from(id.clone()))
            .debug_selector(|| id)
            .min_w_0()
            .rounded(px(4.0))
            .border_1()
            .border_color(gpui::transparent_black())
            .cursor_pointer()
            .role(gpui::Role::Button)
            .aria_label(format!(
                "{} details · {} · {}",
                failure_label(&row.status),
                crate::pickers::harness_display_name(row.status.harness),
                row.device_name
            ))
            .aria_description(guidance(row))
            .aria_expanded(open)
            .tab_index(0)
            .focus_visible(move |el| el.border_color(accent))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_harness_update_details(key.clone(), cx);
            }))
            .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    cx.stop_propagation();
                    this.toggle_harness_update_details(keyboard_key.clone(), cx);
                }
            }));
        div()
            .min_w_0()
            .flex()
            .flex_col()
            .child(toggle)
            .when(open, |el| {
                el.child(
                    div()
                        .debug_selector(|| "harness-update-details-text".into())
                        .pt(px(2.0))
                        .text_size(crate::typography::text_xs())
                        .line_height(crate::typography::ui_rems(15.0))
                        .text_color(theme.text_muted)
                        .child(guidance(row)),
                )
            })
            .into_any_element()
    }

    fn toggle_harness_update_details(&mut self, key: (String, HarnessId), cx: &mut Context<Self>) {
        self.harness_update_details = if self.harness_update_details.as_ref() == Some(&key) {
            None
        } else {
            Some(key)
        };
        cx.notify();
    }

    fn render_harness_update_action(
        &self,
        row: &UpdateRow,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let status = &row.status;
        let device = row.device_id.clone();
        let key_device = device.clone();
        let (label, method) = action(status)?;
        let harness = status.harness;
        let id = format!("harness-update-action-{device}-{harness:?}");
        // The settings/details link is local UI and remains usable offline.
        let available = method.is_none() || row.connected;
        let primary = method == Some(methods::APPLY_HARNESS_UPDATE);
        let enabled = available && !(row.applying && primary);
        let accent = theme.accent;
        Some(
            notification_action(SharedString::from(id.clone()), theme, primary)
                .debug_selector(|| id)
                .opacity(if enabled { 1.0 } else { 0.45 })
                .aria_label(format!(
                    "{label} · {} · {}",
                    crate::pickers::harness_display_name(harness),
                    row.device_name
                ))
                .tab_index(if enabled { 0 } else { -1 })
                .focus_visible(move |el| el.border_color(accent))
                .when(enabled, |button| {
                    button
                        .cursor_pointer()
                        .hover(|el| el.opacity(0.85))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(method) = method {
                                this.run_harness_update_action(device.clone(), method, harness, cx);
                            } else {
                                this.open_device_providers(device.clone(), None, cx);
                            }
                        }))
                        .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                cx.stop_propagation();
                                if let Some(method) = method {
                                    this.run_harness_update_action(
                                        key_device.clone(),
                                        method,
                                        harness,
                                        cx,
                                    );
                                } else {
                                    this.open_device_providers(key_device.clone(), None, cx);
                                }
                            }
                        }))
                })
                .child(if row.applying && primary {
                    "Starting…"
                } else {
                    label
                })
                .into_any_element(),
        )
    }

    /// Shared by the sidebar footer and the fallback when the sidebar is closed.
    pub(super) fn render_harness_update_card(
        &mut self,
        theme: &Theme,
        width: f32,
        floating: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let rows: Vec<_> = visible_rows(&self.harness_update_devices, |id| {
            self.state.read(cx).device_name(id).unwrap_or(id).to_owned()
        })
        .into_iter()
        .filter(|row| {
            !self
                .harness_update_dismissed
                .contains(&dismissal_key(&row.device_id, &row.status))
        })
        .collect();
        let multiple = rows.len() > 1;
        if !multiple {
            self.harness_update_menu = popover::Popup::default();
        }
        let row = rows.first()?;
        let expanded = self.harness_update_menu.is_open();
        let all_updated = rows.iter().all(|row| row.status.phase == Phase::Updated);
        let title = if multiple {
            if all_updated {
                format!("{} agents updated", rows.len())
            } else {
                format!("{} agent updates", rows.len())
            }
        } else {
            crate::pickers::harness_display_name(row.status.harness).to_owned()
        };
        let activity = if rows.iter().any(|row| row.connected && active(&row.status)) {
            Some(
                loaders::mini_glyph_spinner(
                    "home-agent-update-activity",
                    2.0,
                    theme.loader_glyph(),
                    cx.entity_id(),
                    cx,
                )
                .into_any_element(),
            )
        } else if all_updated {
            Some(
                icon(icons::CHECK)
                    .size(px(12.0))
                    .text_color(theme.success)
                    .into_any_element(),
            )
        } else {
            None
        };

        let hover = theme.glass_hover();
        let focus = theme.accent.opacity(0.12);
        let summary = div()
            .id("home-harness-update-summary")
            .debug_selector(|| "home-harness-update-summary".into())
            .min_h(crate::typography::ui_rems(26.0))
            .flex_1()
            .min_w_0()
            .px(px(6.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .rounded(px(popover::MENU_ITEM_RADIUS))
            .when(multiple, |el| {
                el.cursor_pointer()
                    .role(gpui::Role::Button)
                    .aria_label(title.clone())
                    .aria_expanded(expanded)
                    .tab_index(0)
                    .hover(move |el| el.bg(hover))
                    .focus_visible(move |el| el.bg(focus))
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _, _, _| this.harness_update_menu.note_trigger_press()),
                    )
                    .on_click(cx.listener(|this, event, _, cx| {
                        cx.stop_propagation();
                        let was_open = if matches!(event, gpui::ClickEvent::Keyboard(_)) {
                            this.harness_update_menu.is_open()
                        } else {
                            this.harness_update_menu.take_press_was_open()
                        };
                        this.set_harness_updates_expanded(!was_open, cx);
                    }))
            })
            .child(
                div()
                    .flex_none()
                    .w(px(if multiple {
                        MARK_SIZE + MARK_STEP
                    } else {
                        MARK_SIZE
                    }))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(activity.unwrap_or_else(|| mark_stack(&rows, theme).into_any_element())),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(title),
            )
            .when(multiple, |el| {
                el.child(
                    icon(if floating {
                        icons::ALT_ARROW_DOWN
                    } else {
                        icons::ALT_ARROW_UP
                    })
                    .size(px(12.0))
                    .flex_none()
                    .text_color(theme.text_muted),
                )
            });
        let dismissed_keys: Vec<_> = rows
            .iter()
            .map(|row| dismissal_key(&row.device_id, &row.status))
            .collect();
        let keyboard_dismissed_keys = dismissed_keys.clone();
        let dismiss = div()
            .id("harness-update-dismiss")
            .debug_selector(|| "harness-update-dismiss".into())
            .size(px(20.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .cursor_pointer()
            .role(gpui::Role::Button)
            .aria_label("Dismiss update notification")
            .tab_index(0)
            .hover(move |el| el.bg(hover))
            .focus_visible(move |el| el.bg(focus))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.harness_update_dismissed
                    .extend(dismissed_keys.iter().cloned());
                this.set_harness_updates_expanded(false, cx);
                cx.notify();
            }))
            .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    cx.stop_propagation();
                    this.harness_update_dismissed
                        .extend(keyboard_dismissed_keys.iter().cloned());
                    this.set_harness_updates_expanded(false, cx);
                    cx.notify();
                }
            }))
            .child(
                icon(icons::CLOSE)
                    .size(px(12.0))
                    .text_color(theme.text_muted),
            );

        let card = popover::popover_card(theme)
            .id("home-harness-update-card")
            .debug_selector(|| "home-harness-update-card".into())
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .when(floating, |el| el.occlude())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .child(summary)
                    .child(dismiss),
            )
            .when(!multiple, |el| {
                UpdateTooltip::attach(
                    el.child(
                        div()
                            .pl(px(6.0 + MARK_SIZE + 6.0))
                            .pr(px(6.0))
                            .pb(px(2.0))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(self.render_harness_update_detail(row, theme, cx)),
                            )
                            .children(self.render_harness_update_action(row, theme, cx)),
                    ),
                    row,
                )
            });
        let menu = self.harness_update_menu.get().is_some().then(|| {
            let bulk = self.render_harness_update_bulk_action(bulk_targets(&rows), theme, cx);
            let menu = popover::popover_card(theme)
                .id("harness-update-menu")
                .debug_selector(|| "harness-update-menu".into())
                .w(px(width))
                .flex()
                .flex_col()
                .on_mouse_down_out(
                    cx.listener(|this, _, _, cx| this.set_harness_updates_expanded(false, cx)),
                )
                .child(self.render_harness_update_list(&rows, theme, cx))
                .when_some(bulk, |el, bulk| {
                    el.child(popover::menu_separator()).child(bulk)
                })
                .into_any_element();
            let closing = self.harness_update_menu.closing_since();
            if floating {
                popover::anchored_menu_below("harness-update-details", menu, closing)
            } else {
                popover::anchored_menu_above("harness-update-details", menu, closing)
            }
        });
        Some(
            div()
                .relative()
                .w(px(width))
                .flex_none()
                .child(crate::frost::floating_glass(
                    popover::CARD_RADIUS,
                    crate::frost::MENU_BLUR,
                    card,
                ))
                .children(menu)
                .into_any_element(),
        )
    }

    fn render_harness_update_list(
        &mut self,
        rows: &[UpdateRow],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let show_device = rows.iter().any(|row| row.device_id != rows[0].device_id);
        let rail = settings::widgets::rail(
            &mut self.harness_update_scroll,
            "home-harness-update-scrollbar",
            theme,
            cx,
            |shell| &mut shell.harness_update_scroll,
        );
        let scroll = &self.harness_update_scroll.scroll;
        // The project list and the update list are siblings with separate scroll
        // handles. Keep enough of the sidebar available to navigate projects.
        let max_height = (self.viewport_height * 0.25).clamp(48.0, MAX_LIST_HEIGHT);
        popover::menu_scroll_host("home-harness-update-list-host")
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if this.harness_update_scroll.set_list_hovered(*hovered) {
                    cx.notify();
                }
            }))
            .child(popover::faded_menu_list(
                scroll,
                popover::menu_scroll_list("home-harness-update-list", scroll)
                    .debug_selector(|| "home-harness-update-list".into())
                    .min_w_0()
                    .max_h(px(max_height))
                    .flex()
                    .flex_col()
                    .gap(px(popover::MENU_GAP))
                    .children(
                        rows.iter()
                            .map(|row| self.render_harness_update_row(row, show_device, theme, cx)),
                    ),
            ))
            .children(rail)
    }

    fn render_harness_update_row(
        &self,
        row: &UpdateRow,
        show_device: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let status = &row.status;
        let (mark, tint) = crate::pickers::harness_brand_icon(status.harness);
        let element = div()
            .id(SharedString::from(format!(
                "harness-update-row-{}-{:?}",
                row.device_id, status.harness
            )))
            .flex_none()
            .px(px(6.0))
            .py(px(4.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(popover::picker_icon_slot(
                icons::brand_icon(mark, MARK_SIZE, tint.unwrap_or(theme.text_muted))
                    .into_any_element(),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .line_height(crate::typography::ui_rems(17.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .truncate()
                            .child(crate::pickers::harness_display_name(status.harness)),
                    )
                    .when(show_device, |el| {
                        el.child(
                            div()
                                .text_size(crate::typography::text_xs())
                                .line_height(crate::typography::ui_rems(15.0))
                                .text_color(theme.text_muted)
                                .truncate()
                                .child(row.device_name.clone()),
                        )
                    })
                    .child(self.render_harness_update_detail(row, theme, cx)),
            )
            .when(status.phase == Phase::Updated, |el| {
                el.child(
                    icon(icons::CHECK)
                        .size(px(12.0))
                        .flex_none()
                        .text_color(theme.success),
                )
            })
            .children(self.render_harness_update_action(row, theme, cx));
        UpdateTooltip::attach(element, row)
    }

    fn render_harness_update_bulk_action(
        &self,
        targets: Vec<(String, HarnessId)>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        if targets.is_empty() {
            return None;
        }
        let keyboard_targets = targets.clone();
        let accent = theme.accent;
        Some(
            div().flex().justify_end().px(px(6.0)).pt(px(2.0)).child(
                notification_action("harness-update-all", theme, false)
                    .debug_selector(|| "harness-update-all".into())
                    .cursor_pointer()
                    .aria_label("Update all available agents")
                    .tab_index(0)
                    .focus_visible(move |el| el.border_color(accent))
                    .hover(move |el| el.bg(accent.opacity(0.12)).text_color(accent))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.apply_harness_updates(&targets, cx);
                    }))
                    .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            cx.stop_propagation();
                            this.apply_harness_updates(&keyboard_targets, cx);
                        }
                    }))
                    .child("Update all"),
            ),
        )
    }

    fn apply_harness_updates(&mut self, targets: &[(String, HarnessId)], cx: &mut Context<Self>) {
        for (device, harness) in targets {
            self.run_harness_update_action(
                device.clone(),
                methods::APPLY_HARNESS_UPDATE,
                *harness,
                cx,
            );
        }
    }

    pub(super) fn refresh_harness_update_watch(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        if !matches!(state.connection, ConnectionStatus::Ready) {
            self.harness_update_devices.clear();
            self.harness_update_menu = popover::Popup::default();
            return;
        }
        let Some(engine) = state.engine().cloned() else {
            return;
        };
        // Include the connected engine before its registry row arrives. Selection
        // of a chat, project, or composer host must not affect this inventory.
        let devices: std::collections::BTreeMap<_, _> = state
            .devices
            .iter()
            .map(|device| device.id.clone())
            .chain(std::iter::once(engine.engine_info().device_id.clone()))
            .filter(|id| state.device_supports(id, zuse_protocol::capabilities::HARNESS_UPDATES_V1))
            .map(|id| {
                let online = state.device_online(&id, Utc::now());
                (id, online)
            })
            .collect();
        for device in reconcile_devices(&mut self.harness_update_devices, &devices) {
            let updates = self.harness_update_devices.get_mut(&device).unwrap();
            let engine = engine.clone();
            updates.watch = Some(cx.spawn(async move |this, cx| {
                let mut retry = 1;
                loop {
                    let result = engine
                        .client()
                        .subscribe_checked(
                            methods::WATCH_HARNESS_UPDATES,
                            serde_json::json!({ "targetDeviceId": device }),
                        )
                        .await;
                    if let Ok(mut stream) = result {
                        while let Some(value) = stream.recv().await {
                            let Ok(rows) =
                                serde_json::from_value::<Vec<HarnessUpdateStatus>>(value)
                            else {
                                break;
                            };
                            if this
                                .update(cx, |shell, cx| {
                                    let Some(updates) =
                                        shell.harness_update_devices.get_mut(&device)
                                    else {
                                        return;
                                    };
                                    // An update that recovered (a retry or a later
                                    // automatic install) retires its old failure toast.
                                    for status in rows.iter().filter(|status| {
                                        matches!(status.phase, Phase::Updated | Phase::Current)
                                    }) {
                                        crate::toast::dismiss_by_key(
                                            cx,
                                            &failure_toast_key(&device, status.harness),
                                        );
                                    }
                                    updates.statuses = rows;
                                    updates.connected = true;
                                    cx.notify();
                                })
                                .is_err()
                            {
                                return;
                            }
                            retry = 1;
                        }
                    }
                    if this
                        .update(cx, |shell, cx| {
                            if let Some(updates) = shell.harness_update_devices.get_mut(&device) {
                                updates.connected = false;
                                cx.notify();
                            }
                        })
                        .is_err()
                    {
                        return;
                    }
                    cx.background_executor()
                        .timer(Duration::from_secs(retry))
                        .await;
                    retry = (retry * 2).min(15);
                }
            }));
        }
    }

    fn run_harness_update_action(
        &mut self,
        device: String,
        method: &'static str,
        harness: HarnessId,
        cx: &mut Context<Self>,
    ) {
        let state = self.state.read(cx);
        let Some(engine) = state.engine().cloned() else {
            return;
        };
        if !self
            .harness_update_devices
            .get(&device)
            .is_some_and(|updates| updates.online && updates.connected)
            || !state.device_online(&device, Utc::now())
            || !state.device_supports(&device, zuse_protocol::capabilities::HARNESS_UPDATES_V1)
        {
            return;
        }
        if method == methods::APPLY_HARNESS_UPDATE
            && !self
                .harness_update_devices
                .get_mut(&device)
                .unwrap()
                .applying
                .insert(harness)
        {
            return;
        }
        cx.notify();
        let params = serde_json::json!({ "harness": harness, "targetDeviceId": device });
        // Each request owns its lifetime: acting on a second device must not
        // cancel the first device's RPC. Progress comes from independent watches.
        cx.spawn(async move |this, cx| {
            let result = engine.client().call(method, params).await;
            this.update(cx, |shell, cx| {
                if method == methods::APPLY_HARNESS_UPDATE
                    && let Some(updates) = shell.harness_update_devices.get_mut(&device)
                {
                    updates.applying.remove(&harness);
                }
                if let Err(error) = result
                    && !matches!(&error, zuse_rpc::RpcError::Failed(message)
                        if method == methods::APPLY_HARNESS_UPDATE && message == "update cancelled")
                {
                    tracing::warn!(%device, ?harness, %error, "agent update action failed");
                    let device_name = shell
                        .state
                        .read(cx)
                        .device_name(&device)
                        .map(str::to_owned)
                        .unwrap_or_else(|| device.clone());
                    let step = if method == methods::APPLY_HARNESS_UPDATE {
                        HarnessUpdateStep::Install
                    } else {
                        HarnessUpdateStep::Check
                    };
                    let FailureToast {
                        title,
                        description,
                        details,
                    } = failure_toast(&device, &device_name, harness, step, &error.to_string());
                    shell.sidebar_notice =
                        Some(description.as_ref().map_or_else(
                            || title.clone(),
                            |text| format!("{title}. {text}").into(),
                        ));
                    crate::toast::error_with_diagnostics(
                        cx,
                        title,
                        description,
                        failure_toast_key(&device, harness),
                        move |_, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(details.clone()));
                            crate::toast::success(cx, "Update error copied");
                        },
                    );
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn status(phase: Phase) -> HarnessUpdateStatus {
        HarnessUpdateStatus {
            harness: HarnessId::Codex,
            installed_version: Some("1.0".into()),
            latest_version: Some("2.0".into()),
            channel: None,
            source: Default::default(),
            policy: Default::default(),
            phase,
            progress: None,
            checked_at: None,
            error: None,
            can_apply: true,
            manual_command: None,
        }
    }

    fn device(phase: Phase) -> DeviceUpdates {
        DeviceUpdates {
            online: true,
            connected: true,
            statuses: vec![status(phase)],
            applying: Default::default(),
            watch: None,
        }
    }

    fn redraw(cx: &mut gpui::VisualTestContext) {
        cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear();
        });
    }

    /// A ready Shell at the narrowest sidebar width with the given inventory.
    fn narrow_sidebar_shell(
        cx: &mut gpui::TestAppContext,
        devices: BTreeMap<String, DeviceUpdates>,
    ) -> (
        Entity<Shell>,
        &mut gpui::VisualTestContext,
        tempfile::TempDir,
    ) {
        let directory = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
            crate::history::init(
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                cx,
            );
            let mut settings = UiSettings::default();
            settings.sidebar_width = SIDEBAR_MIN;
            settings::init(settings, directory.path(), cx);
        });
        let data_dir = directory.path().to_path_buf();
        let (shell, cx) = cx.add_window_view(move |_, cx| {
            let state = cx.new(|_| {
                let mut state = AppState::new();
                state.connection = ConnectionStatus::Ready;
                state
            });
            let mut shell = Shell::new(
                state,
                EngineBootConfig {
                    target: None,
                    data_dir,
                    ipc_port: 0,
                    edge_url: "http://127.0.0.1:1".into(),
                    edge_token: None,
                    org_id: None,
                    workos_client_id: None,
                    default_harness: HarnessId::Mock,
                },
                cx,
            );
            shell.debug_gate = Some(GatePhase::Ready);
            shell.splash = SplashPhase::Gone;
            shell.reduced_motion = true;
            shell.harness_update_devices = devices;
            shell
        });
        cx.simulate_resize(gpui::size(px(1100.0), px(550.0)));
        cx.update(|_, cx| motion::set_reduced_motion(cx, true));
        redraw(cx);
        (shell, cx, directory)
    }

    #[gpui::test]
    fn updates_fit_the_narrow_sidebar_and_scroll_in_the_popover(cx: &mut gpui::TestAppContext) {
        let devices = (0..8)
            .map(|index| {
                let phase = if index == 0 {
                    Phase::Failed
                } else {
                    Phase::Available
                };
                (format!("device-{index}"), device(phase))
            })
            .collect();
        let (shell, cx, _directory) = narrow_sidebar_shell(cx, devices);
        let sidebar = cx.debug_bounds("sidebar-column").unwrap();
        let footer = cx.debug_bounds("sidebar-footer-row").unwrap();
        let compact = cx.debug_bounds("home-harness-update-card").unwrap();
        assert_eq!(sidebar.size.width, px(SIDEBAR_MIN));
        assert!(compact.left() > sidebar.left() && compact.right() < sidebar.right());
        assert!(compact.bottom() <= footer.top());
        assert!(cx.debug_bounds("home-harness-update-list").is_none());

        let summary = cx.debug_bounds("home-harness-update-summary").unwrap();
        cx.simulate_click(summary.center(), gpui::Modifiers::default());
        redraw(cx);
        let list = cx.debug_bounds("home-harness-update-list").unwrap();
        let bulk = cx.debug_bounds("harness-update-all").unwrap();
        let action = cx
            .debug_bounds("harness-update-action-device-0-Codex")
            .unwrap();
        let menu = cx.debug_bounds("harness-update-menu").unwrap();
        assert_eq!(menu.left(), compact.left());
        assert_eq!(menu.size.width, compact.size.width);
        assert!(menu.bottom() <= compact.top() && list.bottom() <= bulk.top());
        assert!(action.right() <= list.right() - px(popover::MENU_SCROLLBAR_HIT_WIDTH));
        assert_eq!(cx.debug_bounds("sidebar-footer-row").unwrap(), footer);

        cx.simulate_mouse_move(
            gpui::point(action.left() - px(5.0), action.center().y),
            None,
            gpui::Modifiers::default(),
        );
        cx.run_until_parked();
        cx.executor().advance_clock(crate::tooltip::CARD_DELAY);
        cx.run_until_parked();
        redraw(cx);
        let tooltip = cx.debug_bounds("harness-update-tooltip").unwrap();
        assert_eq!(tooltip.size.width, px(UPDATE_TOOLTIP_WIDTH));
        assert!(tooltip.left() >= menu.right());

        let (scroll, projects) = shell.read_with(cx, |shell, _| {
            (
                shell.harness_update_scroll.scroll.clone(),
                shell.sidebar_scroll.clone(),
            )
        });
        assert!(scroll.max_offset().y > px(0.0));
        let project_offset = projects.offset();
        cx.simulate_event(gpui::ScrollWheelEvent {
            position: list.center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-80.0))),
            ..Default::default()
        });
        redraw(cx);
        assert!(scroll.offset().y < px(0.0));
        assert_eq!(projects.offset(), project_offset);
        assert_eq!(
            cx.debug_bounds("home-harness-update-summary").unwrap(),
            summary
        );
        assert_eq!(cx.debug_bounds("harness-update-all").unwrap(), bulk);
        cx.simulate_click(summary.center(), gpui::Modifiers::default());
        assert!(!shell.read_with(cx, |shell, _| shell.harness_update_menu.is_open()));
    }

    #[gpui::test]
    fn failed_check_guidance_is_reachable_without_a_pointer(cx: &mut gpui::TestAppContext) {
        let mut failed = device(Phase::Failed);
        failed.statuses[0].error = Some(HarnessUpdateFailure {
            message: "Couldn't reach the update server. Check the network connection.".into(),
            retryable: true,
            code: Default::default(),
            step: HarnessUpdateStep::Check,
            details: None,
        });
        let devices = BTreeMap::from([("device-0".to_owned(), failed)]);
        let (shell, cx, _directory) = narrow_sidebar_shell(cx, devices);
        assert!(cx.debug_bounds("harness-update-details-text").is_none());
        let toggle = cx
            .debug_bounds("harness-update-details-device-0-Codex")
            .unwrap();
        cx.simulate_click(toggle.center(), gpui::Modifiers::default());
        redraw(cx);
        assert!(cx.debug_bounds("harness-update-details-text").is_some());
        assert!(shell.read_with(cx, |shell, _| shell.harness_update_details.is_some()));
        // The footer card grows upward, so find the control again.
        let toggle = cx
            .debug_bounds("harness-update-details-device-0-Codex")
            .unwrap();
        cx.simulate_click(toggle.center(), gpui::Modifiers::default());
        redraw(cx);
        assert!(cx.debug_bounds("harness-update-details-text").is_none());
    }

    #[test]
    fn failure_toasts_say_what_happened_and_keep_raw_output_for_copying() {
        let raw = "/Users/me/.local/bin/hermes exited with exit status: 1: fatal: Unable to create '/Users/me/.hermes/hermes-agent/.git/index.lock': File exists.";
        let FailureToast {
            title,
            description,
            details,
        } = failure_toast(
            "8d1d8261",
            "MacBook",
            HarnessId::Hermes,
            HarnessUpdateStep::Install,
            raw,
        );
        assert_eq!(title.as_ref(), "Hermes update didn’t finish");
        assert_eq!(
            description.as_deref(),
            Some("Another process was using its files. Try again in a moment.")
        );
        assert!(details.starts_with("Hermes update on MacBook (8d1d8261)"));
        assert!(details.contains("Reason: Busy"));
        assert!(details.contains("index.lock"));
        assert_eq!(
            failure_toast_key("8d1d8261", HarnessId::Hermes),
            "agent-update:8d1d8261:Hermes"
        );
    }

    #[test]
    fn failure_toasts_name_the_step_and_never_repeat_the_generic_line() {
        let raw = "/opt/bin/hermes exited with exit status: 2";
        let toast = |step| failure_toast("d", "MacBook", HarnessId::Hermes, step, raw);
        let install = toast(HarnessUpdateStep::Install);
        assert_eq!(install.title.as_ref(), "Hermes update didn’t finish");
        assert!(install.description.is_none());
        let check = toast(HarnessUpdateStep::Check);
        assert_eq!(check.title.as_ref(), "Hermes update check failed");
        assert!(check.description.is_none());
        let offline = failure_toast(
            "d",
            "MacBook",
            HarnessId::Hermes,
            HarnessUpdateStep::Check,
            "error sending request for url (https://registry.npmjs.org/x)",
        );
        assert_eq!(
            offline.description.as_deref(),
            Some("Couldn’t reach the update server. Check your connection and try again.")
        );
        assert!(
            offline
                .details
                .starts_with("Hermes update check on MacBook (d)")
        );
    }

    #[test]
    fn failed_rows_say_whether_the_check_or_the_install_failed() {
        let mut failed = status(Phase::Failed);
        assert_eq!(failure_label(&failed), "Check failed");
        failed.error = Some(HarnessUpdateFailure::from_raw(
            HarnessUpdateStep::Install,
            "index.lock: File exists",
            true,
        ));
        assert_eq!(failure_label(&failed), "Update failed");
        assert_eq!(
            detail(&failed),
            "Another process was using its files. Try again in a moment."
        );
        failed.error = Some(HarnessUpdateFailure::from_raw(
            HarnessUpdateStep::Check,
            "/opt/bin/codex exited with exit status: 2",
            true,
        ));
        assert_eq!(failure_label(&failed), "Check failed");
        assert_eq!(detail(&failed), "Couldn’t check for updates.");
    }

    #[test]
    fn installing_rows_show_the_engines_retry_and_wait_messages() {
        let mut installing = status(Phase::Installing);
        assert_eq!(detail(&installing), "Installing…");
        installing.progress = Some(zuse_protocol::HarnessUpdateProgress {
            completed_bytes: None,
            total_bytes: None,
            message: Some("Another process is using its files. Trying again…".into()),
        });
        assert_eq!(
            detail(&installing),
            "Another process is using its files. Trying again…"
        );
    }

    #[test]
    fn dismissal_is_scoped_to_device_harness_and_version_not_phase() {
        let available = status(Phase::Available);
        let mut installing = available.clone();
        installing.phase = Phase::Installing;
        assert_eq!(
            dismissal_key("host", &available),
            dismissal_key("host", &installing)
        );
        assert_ne!(
            dismissal_key("host", &available),
            dismissal_key("other", &available)
        );
        installing.latest_version = Some("3.0".into());
        assert_ne!(
            dismissal_key("host", &available),
            dismissal_key("host", &installing)
        );
    }

    #[test]
    fn update_all_only_targets_connected_automatic_updates() {
        let mut devices = BTreeMap::from([
            ("automatic".into(), device(Phase::Available)),
            ("manual".into(), device(Phase::Available)),
            ("offline".into(), device(Phase::Available)),
            ("installing".into(), device(Phase::Installing)),
            ("failed".into(), device(Phase::Failed)),
        ]);
        devices.get_mut("manual").unwrap().statuses[0].can_apply = false;
        devices.get_mut("offline").unwrap().connected = false;
        assert_eq!(
            bulk_targets(&visible_rows(&devices, str::to_owned)),
            vec![("automatic".into(), HarnessId::Codex)]
        );
        devices
            .get_mut("automatic")
            .unwrap()
            .applying
            .insert(HarnessId::Codex);
        assert!(bulk_targets(&visible_rows(&devices, str::to_owned)).is_empty());
        devices.get_mut("automatic").unwrap().applying.clear();
        devices.insert("second-device".into(), device(Phase::Available));
        assert_eq!(
            bulk_targets(&visible_rows(&devices, str::to_owned)).len(),
            2
        );
    }

    #[test]
    fn same_agent_on_two_hosts_keeps_both_identities_and_progress() {
        let mut devices = BTreeMap::from([
            ("desktop".into(), device(Phase::Available)),
            ("laptop".into(), device(Phase::Installing)),
        ]);
        let rows = visible_rows(&devices, |id| format!("My {id}"));
        assert_eq!(rows.len(), 2);
        assert_eq!(
            (&*rows[0].device_id, &*rows[0].device_name),
            ("desktop", "My desktop")
        );
        assert_eq!(
            (&*rows[1].device_id, &*rows[1].device_name),
            ("laptop", "My laptop")
        );
        assert_eq!(action(&rows[0].status).unwrap().0, "Update");
        assert!(action(&rows[1].status).is_none());
        assert!(active(&rows[1].status));

        // A phase transition must not move the clicked device's row.
        devices.get_mut("desktop").unwrap().statuses[0].phase = Phase::Downloading;
        devices.get_mut("laptop").unwrap().statuses[0].phase = Phase::Updated;
        let rows = visible_rows(&devices, str::to_owned);
        assert_eq!(
            rows.iter()
                .map(|r| r.device_id.as_str())
                .collect::<Vec<_>>(),
            ["desktop", "laptop"]
        );
        assert_eq!(action(&rows[0].status).unwrap().0, "Cancel");
        assert_eq!(rows[1].status.phase, Phase::Updated);
    }

    #[test]
    fn disconnect_retains_notice_but_reconnect_waits_for_fresh_status() {
        let mut devices = BTreeMap::from([("laptop".into(), device(Phase::Available))]);
        assert!(
            reconcile_devices(&mut devices, &BTreeMap::from([("laptop".into(), false)])).is_empty()
        );
        let rows = visible_rows(&devices, str::to_owned);
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].connected);
        assert_eq!(rows[0].status.phase, Phase::Available);

        assert_eq!(
            reconcile_devices(&mut devices, &BTreeMap::from([("laptop".into(), true)])),
            ["laptop"]
        );
        assert!(!visible_rows(&devices, str::to_owned)[0].connected);
        devices.get_mut("laptop").unwrap().connected = true;
        assert!(visible_rows(&devices, str::to_owned)[0].connected);
    }

    #[test]
    fn presence_changes_only_restart_the_affected_host() {
        let mut devices = BTreeMap::from([
            ("desktop".into(), device(Phase::Available)),
            ("laptop".into(), device(Phase::Available)),
        ]);
        for updates in devices.values_mut() {
            updates.watch = Some(Task::ready(()));
        }
        let mut desired = BTreeMap::from([("desktop".into(), true), ("laptop".into(), true)]);
        assert!(reconcile_devices(&mut devices, &desired).is_empty());
        desired.insert("laptop".into(), false);
        assert!(reconcile_devices(&mut devices, &desired).is_empty());
        assert!(devices["desktop"].watch.is_some());
        assert!(devices["desktop"].connected);
        assert!(devices["laptop"].watch.is_none());
        desired.insert("laptop".into(), true);
        assert_eq!(reconcile_devices(&mut devices, &desired), ["laptop"]);
    }

    #[test]
    fn inventory_removes_departed_hosts_and_hides_current_agents() {
        let mut devices = BTreeMap::from([
            ("removed".into(), device(Phase::Available)),
            ("current".into(), device(Phase::Current)),
        ]);
        let start = reconcile_devices(
            &mut devices,
            &BTreeMap::from([
                ("current".into(), true),
                ("new".into(), true),
                ("offline".into(), false),
            ]),
        );
        assert_eq!(start, ["current", "new"]);
        assert!(!devices.contains_key("removed"));
        assert!(visible_rows(&devices, str::to_owned).is_empty());
        devices.get_mut("new").unwrap().statuses = vec![status(Phase::Available)];
        devices.get_mut("new").unwrap().connected = true;
        let rows = visible_rows(&devices, str::to_owned);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].device_id, "new");
    }
}
