//! Settings → Devices (feature-inventory §1.5): the device registry — name,
//! platform, last-seen, an Online/Offline badge, a "This device" badge, click-to-copy id,
//! and a Rename dialog (Mutate renameDevice).

use crate::localization::message as tr;
use chrono::{DateTime, Utc};
use gpui::{
    AnyElement, ClipboardItem, Context, Entity, SharedString, Subscription, Task, Window, div,
    prelude::*, px,
};
use std::time::Duration;
use zuse_i18n::messages as msg;

use zuse_protocol::WorkspaceScope;
use zuse_rpc::methods;

pub(crate) use super::managed_access::{ComputerRemoved, RemoveAccountComputer};
use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::popover;
use crate::settings::widgets;
use crate::state::AppState;
use crate::theme::Theme;
impl gpui::EventEmitter<ComputerRemoved> for DevicesPage {}
impl gpui::EventEmitter<RemoveAccountComputer> for DevicesPage {}

/// A device that pinged within this window shows a presence dot (engines
/// heartbeat every 15s; 70s tolerates a couple of missed beats).
pub const DEVICE_ONLINE_WINDOW_SECS: i64 = 70;

/// Presence: last-seen within the online window (future timestamps count). Pure.
pub fn device_online(last_seen: Option<DateTime<Utc>>, now: DateTime<Utc>) -> bool {
    last_seen
        .is_some_and(|at| now.signed_duration_since(at).num_seconds() <= DEVICE_ONLINE_WINDOW_SECS)
}

/// Compact last-seen line. Pure.
pub fn format_last_seen(last_seen: Option<DateTime<Utc>>, now: DateTime<Utc>) -> String {
    let Some(at) = last_seen else {
        return "never seen".to_string();
    };
    let secs = now.signed_duration_since(at).num_seconds();
    if secs < 60 {
        "just now".to_string()
    } else if secs < 3600 {
        format!("{}m ago", secs / 60)
    } else if secs < 86_400 {
        format!("{}h ago", secs / 3600)
    } else {
        format!("{}d ago", secs / 86_400)
    }
}

/// Scope-aware copy: a local registry describes only the active local
/// workspace and must not imply that account device metadata is already live.
pub fn devices_subtitle(scope: Option<WorkspaceScope>) -> &'static str {
    match scope {
        Some(WorkspaceScope::Local) => "Devices in this local workspace.",
        Some(WorkspaceScope::Synced) => "Devices synced to this workspace.",
        Some(WorkspaceScope::Development) | None => "Devices in this workspace.",
    }
}

struct RenameDialog {
    device_id: String,
    input: Entity<ComposerInput>,
    _events: Subscription,
}

/// How Remote access shows the machines: a map of connections, or rows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DevicesView {
    Map,
    List,
}

pub struct DevicesPage {
    state: Entity<AppState>,
    view: DevicesView,
    scroll: widgets::PageScroll,
    pairing: Entity<crate::settings::pairing::PairingCard>,
    managed: Entity<crate::settings::managed_access::ManagedAccessCard>,
    rename: Option<RenameDialog>,
    /// Device id whose id-chip shows "Copied" right now.
    copied: Option<String>,
    error: Option<SharedString>,
    task: Option<Task<()>>,
    copy_task: Option<Task<()>>,
    _observe: Subscription,
    _managed: Subscription,
    _managed_paint: Subscription,
    _pairing_paint: Subscription,
    storage_focus: gpui::FocusHandle,
}

impl DevicesPage {
    pub(crate) fn remove_account_computer(
        &mut self,
        computer: &ComputerRemoved,
        cx: &mut Context<Self>,
    ) {
        self.managed
            .update(cx, |card, cx| card.remove_computer(computer, cx));
    }

    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&state, |_, _, cx| cx.notify());
        let pairing = cx.new(|cx| crate::settings::pairing::PairingCard::new(state.clone(), cx));
        let managed =
            cx.new(|cx| crate::settings::managed_access::ManagedAccessCard::new(state.clone(), cx));
        cx.subscribe(&managed, |_: &mut Self, _, event: &ComputerRemoved, cx| {
            cx.emit(event.clone())
        })
        .detach();
        cx.subscribe(
            &managed,
            |_: &mut Self, _, event: &RemoveAccountComputer, cx| cx.emit(event.clone()),
        )
        .detach();
        let managed_events = cx.subscribe(
            &managed,
            |this: &mut Self, _, _: &crate::settings::managed_access::AccessChanged, cx| {
                this.pairing.update(cx, |card, cx| card.refresh(cx));
            },
        );
        let managed_paint = cx.observe(&managed, |_, _, cx| cx.notify());
        let pairing_paint = cx.observe(&pairing, |_, _, cx| cx.notify());
        // A tailnet computer that allowed this one opens like any paired computer.
        cx.subscribe(
            &pairing,
            |_: &mut Self, _, opened: &crate::settings::pairing::OpenPaired, cx| {
                let target = opened.0.clone();
                if let Some(window) = cx.active_window() {
                    let _ = window.update(cx, move |_, window, cx| {
                        crate::open_remote_workspace(
                            crate::state::RemoteTarget::Paired(target),
                            window,
                            cx,
                        )
                    });
                }
            },
        )
        .detach();
        Self {
            _managed: managed_events,
            _managed_paint: managed_paint,
            _pairing_paint: pairing_paint,
            managed,
            pairing,
            state,
            scroll: widgets::PageScroll::default(),
            rename: None,
            copied: None,
            error: None,
            task: None,
            copy_task: None,
            _observe: observe,
            storage_focus: cx.focus_handle().tab_stop(true),
            view: DevicesView::Map,
        }
    }

    pub(crate) fn refresh_computers(&mut self, cx: &mut Context<Self>) {
        self.pairing.update(cx, |pairing, cx| pairing.refresh(cx));
        self.managed.update(cx, |managed, cx| managed.refresh(cx));
    }

    pub(crate) fn open_rename(
        &mut self,
        device_id: String,
        current: String,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| ComposerInput::new("Device name", cx));
        input.update(cx, |input, cx| input.set_text(current, cx));
        let events = cx.subscribe(&input, |this: &mut Self, _, event, cx| {
            if matches!(event, ComposerInputEvent::Submitted) {
                this.submit_rename(cx);
            }
        });
        self.rename = Some(RenameDialog {
            device_id,
            input,
            _events: events,
        });
        cx.notify();
    }

    /// Escape that reached Settings unclaimed closes the rename dialog first,
    /// so it never closes Settings under the dialog. Returns whether it did.
    pub(crate) fn dismiss_on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self
            .pairing
            .update(cx, |card, cx| card.dismiss_on_escape(cx))
            || self
                .managed
                .update(cx, |card, cx| card.dismiss_on_escape(cx))
        {
            return true;
        }
        if self.rename.take().is_none() {
            return false;
        }
        cx.notify();
        true
    }

    fn submit_rename(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.rename.take() else {
            return;
        };
        let name = dialog.input.read(cx).text().trim().to_string();
        if name.is_empty() {
            cx.notify();
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let params = serde_json::json!({
            "op": "renameDevice",
            "deviceId": dialog.device_id,
            "name": name,
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = engine.client().call(methods::MUTATE, params).await;
            this.update(cx, |page, cx| {
                if let Err(err) = result {
                    page.error = Some(format!("Rename failed: {err}").into());
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn copy_id(&mut self, device_id: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(device_id.clone()));
        self.copied = Some(device_id);
        self.copy_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            this.update(cx, |page, cx| {
                page.copied = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn render_rename_dialog(
        &mut self,
        viewport: gpui::Size<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::of(cx).for_popup();
        let dialog = self.rename.as_ref()?;
        let input = dialog.input.clone();
        let card = popover::dialog_card(&theme)
            .id("rename-device-card")
            .role(gpui::Role::Dialog)
            .aria_label(tr(cx, msg::native::rename_device))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.rename = None;
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .child(popover::dialog_title(&theme, "Rename device"))
            .child(
                div()
                    .mt(px(12.0))
                    .child(popover::dialog_field(input.into_any_element())),
            )
            .child(
                popover::dialog_footer(&theme)
                    .child(
                        widgets::text_action(
                            &theme,
                            widgets::ActionTone::Quiet,
                            tr(cx, msg::settings::organizations_cancel),
                        )
                        .id("rename-cancel")
                        .tab_index(0)
                        .role(gpui::Role::Button)
                        .focus_visible(|s| s.border_2().border_color(theme.accent).opacity(1.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.rename = None;
                            cx.notify();
                        })),
                    )
                    .child(
                        widgets::text_action(
                            &theme,
                            widgets::ActionTone::Solid,
                            tr(cx, msg::settings::model_connections_rename),
                        )
                        .id("rename-save")
                        .tab_index(0)
                        .role(gpui::Role::Button)
                        .focus_visible(|s| s.border_2().border_color(theme.accent).opacity(1.0))
                        .on_click(cx.listener(|this, _, _, cx| this.submit_rename(cx))),
                    ),
            )
            .into_any_element();
        Some(popover::modal("rename-device-dialog", viewport, card))
    }

    fn on_scroll_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.set_list_hovered(*hovered) {
            cx.notify();
        }
    }
}

impl popover::ScrollRailHost for DevicesPage {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        self.scroll.rail_bar()
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.scroll.rail_scroll()
    }
}

/// Human platform label (zuse settings.devices.tsx `platformLabel`).
pub fn platform_label(platform: &str) -> &str {
    match platform {
        "macos" | "darwin" => "macOS",
        "linux" => "Linux",
        "windows" => "Windows",
        "web" => "Web",
        "ios" => "iOS",
        "android" => "Android",
        other => other,
    }
}

/// Short device id for the click-to-copy chip (`abcd1234…wxyz`).
pub fn short_id(id: &str) -> String {
    if id.len() > 12 {
        format!("{}…{}", &id[..8], &id[id.len() - 4..])
    } else {
        id.to_string()
    }
}

impl DevicesPage {
    /// Map | List, as one segmented control.
    fn view_toggle(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let segment = |view: DevicesView, label: &'static str, cx: &mut Context<Self>| {
            let active = self.view == view;
            let id = match view {
                DevicesView::Map => "devices-view-map",
                DevicesView::List => "devices-view-list",
            };
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .role(gpui::Role::Tab)
                .aria_label(label)
                .tab_index(0)
                .h(px(24.))
                .px(px(10.))
                .flex()
                .items_center()
                .rounded(px(6.))
                .text_size(px(12.))
                .cursor_pointer()
                .text_color(if active { theme.text } else { theme.text_muted })
                .when(active, |v| {
                    v.bg(crate::theme::wash(0.1))
                        .font_weight(gpui::FontWeight::MEDIUM)
                })
                .when(!active, |v| v.hover(|v| v.text_color(theme.text)))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.view = view;
                    cx.notify();
                }))
        };
        div()
            .flex()
            .items_center()
            .gap(px(2.))
            .p(px(2.))
            .rounded(px(8.))
            .bg(crate::theme::wash(0.04))
            .child(segment(DevicesView::Map, "Map", cx))
            .child(segment(DevicesView::List, "List", cx))
            .into_any_element()
    }
}

impl Render for DevicesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::toast::take_error(&mut self.error, cx);
        let theme = Theme::of(cx).for_settings_surface();
        let now = Utc::now();
        let (devices, local_id, workspace_scope) = {
            let state = self.state.read(cx);
            (
                state.devices.clone(),
                state.local_device_id.clone(),
                state.workspace_scope,
            )
        };
        // Reaching this computer through the account is the relay under another name; the relay
        // row ("Coming soon") stands for both until it ships.
        let pairing = self.pairing.update(cx, |card, cx| card.parts(None, cx));
        let paired = pairing.device_rows.len();
        let computer_rows = self
            .managed
            .update(cx, |card, cx| card.computer_rows(paired, cx));
        let account_dialog = self.managed.update(cx, |card, cx| card.dialog(cx));
        let ssh_routes = crate::ssh_routes::statuses(cx);
        // Every machine, for the Map view: computers this one opens, then the account's, then
        // devices paired to this one.
        let mut machines: Vec<super::machine_map::Machine> =
            match window.root::<crate::shell::Shell>().flatten() {
                None => Vec::new(),
                Some(shell) => {
                    let shell = shell.read(cx);
                    shell
                        .saved_computers(cx)
                        .into_iter()
                        .map(|computer| {
                            let route = shell.route_label(&computer.key);
                            let ssh = shell.ssh_port(&computer.key).and_then(|port| {
                                ssh_routes.iter().find(|status| status.port == port)
                            });
                            // A short status on the node; the address and any error on hover.
                            let detail = if computer.online {
                                "Connected"
                            } else {
                                "Offline"
                            };
                            let about = ssh.map(|ssh| {
                                let address = ssh.forward.target.display();
                                match ssh.bind_error.clone().or(ssh.health.error.clone()) {
                                    Some(error) if !computer.online => {
                                        format!("SSH · {address}\n{error}")
                                    }
                                    _ => format!("SSH · {address}"),
                                }
                            });
                            super::machine_map::Machine {
                                label: computer.label,
                                detail: detail.to_owned(),
                                about,
                                route: route.to_owned(),
                                link: if computer.online {
                                    super::machine_map::Link::InUse
                                } else {
                                    super::machine_map::Link::Offline
                                },
                                glyph: if route == "SSH" {
                                    "terminal"
                                } else {
                                    "monitor"
                                },
                            }
                        })
                        .collect()
                }
            };
        let this_computer = local_id
            .as_deref()
            .and_then(|id| devices.iter().find(|device| device.id == id))
            .map(|device| device.name.clone())
            .unwrap_or_else(|| "This computer".to_owned());
        // The account can list this same computer again (another Zuse install on it); the map
        // already shows it first, reached directly, so it isn't drawn twice.
        machines.extend(
            self.managed
                .read(cx)
                .machines()
                .into_iter()
                .filter(|machine| machine.label != this_computer),
        );
        machines.extend(self.pairing.read(cx).machines());
        // This computer heads the map: the app always uses it, directly.
        let this_machine = super::machine_map::Machine {
            label: this_computer.clone(),
            detail: "Connected".to_owned(),
            about: None,
            route: super::machine_map::THIS_DEVICE.to_owned(),
            link: super::machine_map::Link::InUse,
            glyph: "laptop",
        };
        let view = if machines.is_empty() {
            DevicesView::List
        } else {
            self.view
        };
        let toggle = (!machines.is_empty()).then(|| self.view_toggle(&theme, cx));
        // Saved computers list in the Devices card after the paired and account ones.
        let saved_offset = paired + computer_rows.len();
        let saved_rows: Vec<AnyElement> = match window.root::<crate::shell::Shell>().flatten() {
            None => Vec::new(),
            Some(shell) => shell
                .read(cx)
                .saved_computers(cx)
                .into_iter()
                .enumerate()
                .map(|(index, computer)| {
                    let crate::pickers::ComputerChoice {
                        key, label, online, ..
                    } = computer;
                    let ssh = shell
                        .read(cx)
                        .ssh_port(&key)
                        .and_then(|port| ssh_routes.iter().find(|route| route.port == port));
                    let ssh_line =
                        ssh.map(|route| format!("SSH · {}", route.forward.target.display()));
                    // Why an SSH computer is offline, in its own words.
                    let ssh_error = ssh
                        .filter(|_| !online)
                        .and_then(|route| route.bind_error.clone().or(route.health.error.clone()));
                    let shell = shell.clone();
                    let selector = format!("saved-computer-remove-{label}");
                    let remove = tr(cx, |l| {
                        msg::providers::add_computer_dialog_remove(l, &label)
                    });
                    let offline = format!("saved-computer-offline-{label}");
                    widgets::card_row(&theme, index + saved_offset == 0)
                        .flex_nowrap()
                        .child(super::pairing::row_glyph(
                            &theme,
                            if ssh_line.is_some() {
                                "terminal"
                            } else {
                                "monitor"
                            },
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(widgets::row_title(&theme, label))
                                .when(!online || ssh_line.is_some(), |copy| {
                                    let mut meta = Vec::new();
                                    if let Some(line) = ssh_line {
                                        meta.push(div().child(line).into_any_element());
                                    }
                                    if !online {
                                        meta.push(
                                            div()
                                                .debug_selector(move || offline)
                                                .child("Offline")
                                                .into_any_element(),
                                        );
                                    }
                                    copy.child(widgets::meta_line(&theme, meta))
                                })
                                .when_some(ssh_error, |copy, error| {
                                    copy.child(
                                        div()
                                            .mt(px(2.))
                                            .text_size(crate::typography::text_xs())
                                            .line_height(px(16.))
                                            .text_color(theme.danger)
                                            .child(SharedString::from(error)),
                                    )
                                }),
                        )
                        .child(
                            super::pairing::row_button(
                                &theme,
                                widgets::ActionTone::Quiet,
                                ("saved-computer-remove", index),
                            )
                            .debug_selector(move || selector)
                            .aria_label(remove)
                            .text_color(theme.text_muted)
                            .child(crate::localization::text("common-remove", cx))
                            .on_click(move |_, _, cx| {
                                shell
                                    .update(cx, |shell, cx| shell.request_remove_computer(&key, cx))
                            }),
                        )
                        .into_any_element()
                })
                .collect(),
        };
        let copied = self.copied.clone();
        let dialog = self.render_rename_dialog(window.viewport_size(), cx);
        // Split into this device and the rest; each renders as rows in one
        // block, like every other settings page.
        let (local, others): (Vec<_>, Vec<_>) = devices
            .into_iter()
            .enumerate()
            .partition(|(_, device)| local_id.as_deref() == Some(device.id.as_str()));
        let device_row = |ix: usize, device: zuse_protocol::Device, first: bool| {
            let online = device_online(device.last_seen_at, now);
            let is_local = local_id.as_deref() == Some(device.id.as_str());
            let id_copied = copied.as_deref() == Some(device.id.as_str());
            let copy_id = device.id.clone();
            let rename_id = device.id.clone();
            let rename_name = device.name.clone();
            let mut meta: Vec<AnyElement> = vec![
                div()
                    .child(SharedString::from(
                        platform_label(&device.platform).to_string(),
                    ))
                    .into_any_element(),
            ];
            if let Some(version) = device.version.as_deref().filter(|v| !v.is_empty()) {
                meta.push(
                    div()
                        .child(SharedString::from(format!("v{version}")))
                        .into_any_element(),
                );
            }
            // Presence only says something about other devices.
            if !is_local {
                meta.push(if online {
                    div()
                        .text_color(theme.success_muted)
                        .child(SharedString::from("Online"))
                        .into_any_element()
                } else {
                    div()
                        .child(SharedString::from(format!(
                            "Last seen {}",
                            format_last_seen(device.last_seen_at, now)
                        )))
                        .into_any_element()
                });
            }
            widgets::card_row(&theme, first)
                .child(
                    div()
                        .flex_1()
                        .min_w(px(160.0))
                        .child(widgets::row_title(&theme, device.name.clone()))
                        .child(widgets::meta_line(&theme, meta)),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            widgets::text_action(
                                &theme,
                                widgets::ActionTone::Quiet,
                                if id_copied {
                                    crate::localization::text("settings-cloud_api_keys_copied", cx)
                                } else {
                                    ("Copy ID").to_string()
                                },
                            )
                            .id(("device-id", ix))
                            .tab_index(0)
                            .role(gpui::Role::Button)
                            .aria_label(format!("Copy device ID {}", device.id))
                            .focus_visible(|s| s.border_2().border_color(theme.accent))
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.copy_id(copy_id.clone(), cx);
                                },
                            )),
                        )
                        .child(
                            widgets::text_action(
                                &theme,
                                widgets::ActionTone::Filled,
                                tr(cx, msg::settings::model_connections_rename),
                            )
                            .id(("device-rename", ix))
                            .tab_index(0)
                            .role(gpui::Role::Button)
                            .aria_label(format!("Rename {}", device.name))
                            .focus_visible(|s| s.border_2().border_color(theme.accent))
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.open_rename(rename_id.clone(), rename_name.clone(), cx);
                                },
                            )),
                        ),
                )
                .into_any_element()
        };
        let local_block = (!local.is_empty()).then(|| {
            let mut block = widgets::section_card(&theme).mt_0();
            for (n, (ix, device)) in local.into_iter().enumerate() {
                block = block.child(device_row(ix, device, n == 0));
            }
            block
        });
        let has_others = !others.is_empty();
        let others_block = if others.is_empty() {
            widgets::section_card(&theme).mt_0().child(
                widgets::card_row(&theme, true).child(
                    div()
                        .text_size(crate::typography::text_sm())
                        .text_color(theme.text_muted)
                        .child(SharedString::from(
                            "Sign in on another device to see it here.",
                        )),
                ),
            )
        } else {
            let mut block = widgets::section_card(&theme).mt_0();
            for (n, (ix, device)) in others.into_iter().enumerate() {
                block = block.child(device_row(ix, device, n == 0));
            }
            block
        };
        let card = div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .when_some(local_block, |el, block| {
                el.child(
                    widgets::group(
                        &theme,
                        tr(cx, msg::settings::model_connections_local_scope),
                        "",
                    )
                    .child(block),
                )
            })
            // A local-only workspace never has other devices to list.
            // Account devices appear once there are some; an empty card only adds noise.
            .when(
                workspace_scope != Some(WorkspaceScope::Local) && has_others,
                |el| {
                    el.child(
                        widgets::group(&theme, tr(cx, msg::native::other_devices), "")
                            .child(others_block),
                    )
                },
            );

        let scrollbar = popover::rail(self, "devices-page-scrollbar", &theme, cx);
        div()
            .id("devices-page-host")
            .relative()
            .size_full()
            .on_hover(cx.listener(Self::on_scroll_hovered))
            .child(
                crate::edge_fade::edge_faded(
                    16.0,
                    true,
                    true,
                    div()
                        .id("devices-page")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll.scroll)
                        .child(
                            widgets::settings_page_column(window)
                                .child(widgets::section_title(
                                    &theme,
                                    &tr(cx, msg::settings::settings_page_remote_access),
                                    &tr(cx, msg::native::use_this_computer_from_your_phone_a_browser_or_another_computer),
                                ))
                                .child({
                                    let empty = pairing.device_rows.is_empty() && computer_rows.is_empty() && saved_rows.is_empty();
                                    let advanced_open = pairing.advanced.is_some();
                                    let devices = widgets::section_card(&theme).mt_0();
                                    let devices = if view == DevicesView::Map {
                                        devices.child(super::machine_map::machine_map(&theme, std::iter::once(this_machine).chain(machines).collect()))
                                    } else if empty {
                                        devices.child(widgets::card_row(&theme, true).child(
                                            div()
                                                .text_size(crate::typography::text_xs())
                                                .text_color(theme.text_muted)
                                                .child("No devices yet. Use Connect device to pair your phone."),
                                        ))
                                    } else {
                                        devices.children(pairing.device_rows).children(computer_rows).children(saved_rows)
                                    };
                                    widgets::section_stack()
                                        .child(widgets::group(&theme, "This computer", "").child(pairing.hero))
                                        .when_some(pairing.requests, |v, requests| {
                                            v.child(widgets::group(&theme, "Asking to connect", "").child(requests))
                                        })
                                        .child(
                                            widgets::group_with_action(
                                                &theme,
                                                "Devices",
                                                "",
                                                Some(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(8.))
                                                        .children(toggle)
                                                        .child(pairing.add_computer)
                                                        .into_any_element(),
                                                ),
                                            )
                                            .child(devices),
                                        )
                                        .when_some(pairing.tailnet, |v, tailnet| {
                                            v.child(widgets::group(&theme, "On your tailnet", "").child(tailnet))
                                        })
                                        .child(div().flex().flex_col().gap(px(12.))
                                            .child(pairing.advanced_toggle)
                                            .when(advanced_open, |v| v
                                                .children(pairing.advanced)
                                                .child(card)))
                                }),
                        ),
                )
                .fade_overflow_y(&self.scroll.scroll),
            )
            .children(scrollbar)
            .children(pairing.dialog)
            .children(account_dialog)
            .when_some(dialog, |el, dialog| el.child(dialog))
    }
}
