//! Chat-scoped desktop access. OS setup never silently changes this choice.
use super::*;
use crate::icons;
use zuse_protocol::desktop::{Access, AccessMode};

#[derive(Default)]
pub(super) struct Desktop {
    pub(super) key: Option<(String, String)>,
    pub(super) access: Access,
    pub(super) loaded: bool,
    pub(super) draft: bool,
    pub(super) busy: bool,
    reading: bool,
    pub(super) open: bool,
    pub(super) task: Option<Task<()>>,
    pub(super) poll: Option<Task<()>>,
    pub(super) preflight: Option<Task<()>>,
    pub(super) checked: bool,
}
impl Composer {
    fn desktop_request(&mut self, mode: Option<AccessMode>, cx: &mut Context<Self>) {
        if self.desktop.busy || (mode.is_none() && self.desktop.reading) {
            return;
        }
        let Some((chat, device)) = self.desktop.key.clone() else {
            return;
        };
        let Some(engine) = self.state.read(cx).engine().map(|e| e.controller()) else {
            return;
        };
        let draft = self.desktop.draft;
        if draft && mode == Some(AccessMode::Off) {
            self.desktop.access = Access::default();
            cx.notify();
            return;
        }
        self.desktop.busy = mode.is_some();
        self.desktop.reading = mode.is_none();
        let key = (chat.clone(), device.clone());
        let mut params = serde_json::json!({"chatId":chat,"targetDeviceId":device});
        if let Some(mode) = mode {
            params["mode"] = serde_json::json!(mode);
        }
        self.desktop.task = Some(cx.spawn(async move |this, cx| {
            let result = if draft {
                engine.client().call(methods::COMPUTER_USE_STATUS, serde_json::json!({"targetDeviceId":device})).await.and_then(|v| {
                    let status: zuse_protocol::desktop::SetupStatus = serde_json::from_value(v).map_err(|e| RpcError::Failed(e.to_string()))?;
                    if !status.enabled || !status.ready { return Err(RpcError::Failed("Finish Settings → Computer use before enabling this message. Your draft is preserved.".into())); }
                    Ok(serde_json::json!(Access { mode: mode.unwrap_or_default(), active: false }))
                })
            } else { engine.client().call(methods::DESKTOP_ACCESS, params).await };
            let _ = this.update(cx, |composer, cx| {
                if composer.desktop.key.as_ref() != Some(&key) {
                    return;
                }
                composer.desktop.busy = false;
                composer.desktop.reading = false;
                match result.and_then(|v| {
                    serde_json::from_value::<Access>(v).map_err(|e| RpcError::Failed(e.to_string()))
                }) {
                    Ok(access) => {
                        composer.desktop.access = access;
                        composer.desktop.loaded = true;
                    }
                    Err(error) if mode.is_some() => {
                        let needs_setup = error.to_string().contains("Settings");
                        let local = composer.state.read(cx).local_device_id.as_deref() == Some(&key.1);
                        composer.failure = Some(error.to_string().into());
                        composer.failure_key = if draft { None } else { Some(key.0) };
                        if needs_setup && local { cx.emit(ComposerEvent::WorkspaceCommand(WorkspaceCommand::ComputerUse)); }
                    }
                    Err(_) => {
                        composer.desktop.loaded = false;
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Rebind every operation to the selected chat's execution host. No choice
    /// from one chat or an old async response can enable another one.
    pub(super) fn sync_desktop(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let draft = state.selected_chat_row().is_none();
        let key = state
            .selected_chat_row()
            .map(|chat| (chat.id.clone(), chat.device_id.clone()))
            .or_else(|| {
                state
                    .effective_device_id()
                    .or_else(|| state.local_device_id.clone())
                    .map(|device| (format!("draft:{}", self.current_key), device))
            });
        if self.desktop.key == key {
            return;
        }
        self.desktop = Desktop {
            key,
            draft,
            loaded: draft,
            ..Default::default()
        };
        if self.desktop.key.is_none() || draft {
            return;
        }
        self.desktop_request(None, cx);
        self.desktop.poll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                if this
                    .update(cx, |composer, cx| composer.desktop_request(None, cx))
                    .is_err()
                {
                    return;
                }
            }
        }));
    }

    /// A deliberate Send checks current grants first. Success only retries that
    /// same send if its chat and draft still match; finishing setup never sends.
    pub(super) fn desktop_preflight(
        &mut self,
        text: &str,
        queue: bool,
        steer: bool,
        keep_draft: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.desktop.checked {
            self.desktop.checked = false;
            return false;
        }
        if self.desktop.access.mode == AccessMode::Off {
            return false;
        }
        if self.desktop.preflight.is_some() {
            return true;
        }
        let Some(key) = self.desktop.key.clone() else {
            return false;
        };
        let Some(engine) = self.state.read(cx).engine().map(|e| e.controller()) else {
            return true;
        };
        let text = text.to_owned();
        let original_draft = self.input.read(cx).text().to_string();
        let selection = self.state.read(cx).selected_chat.clone();
        self.desktop.preflight = Some(cx.spawn(async move |this, cx| {
            let result = engine.client().call(methods::COMPUTER_USE_STATUS, serde_json::json!({"targetDeviceId":key.1})).await;
            let _ = this.update(cx, |composer, cx| {
                if composer.desktop.key.as_ref() != Some(&key) || composer.state.read(cx).selected_chat != selection { return; }
                composer.desktop.preflight = None;
                match result.and_then(|v| serde_json::from_value::<zuse_protocol::desktop::SetupStatus>(v).map_err(|e| RpcError::Failed(e.to_string()))) {
                    Ok(status) if status.enabled && status.ready => {
                        if composer.input.read(cx).text() == original_draft && composer.desktop.access.mode != AccessMode::Off && !composer.desktop.busy {
                            composer.desktop.checked = true;
                            composer.send(text, queue, steer, keep_draft, cx);
                        }
                    }
                    Ok(_) => {
                        composer.failure = Some("Computer access needs setup. Open Settings → Computer use, then press Send again. Your draft is preserved.".into());
                        let local = composer.state.read(cx).local_device_id.as_deref() == Some(&key.1);
                        composer.failure_key = selection.clone();
                        if local { cx.emit(ComposerEvent::WorkspaceCommand(WorkspaceCommand::ComputerUse)); }
                    }
                    Err(error) => {
                        composer.failure = Some(format!("Could not check computer access: {error}. Your draft is preserved.").into());
                        composer.failure_key = selection.clone();
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
        true
    }

    pub(super) fn render_desktop_control(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        self.sync_desktop(cx);
        let mode = self.desktop.access.mode;
        let label = match mode {
            AccessMode::Off => "Computer off",
            AccessMode::Once => "Computer · next message",
            AccessMode::Chat => "Computer on",
        };
        let tint = if mode == AccessMode::Off {
            theme.text_muted
        } else {
            theme.accent
        };
        div()
            .id("composer-computer-access")
            .relative()
            .flex_none()
            .on_key_down(cx.listener(|composer, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && composer.desktop.open {
                    composer.desktop.open = false;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(
                div()
                    .id("composer-computer-trigger")
                    .role(Role::Button)
                    .aria_label(label)
                    .aria_expanded(self.desktop.open)
                    .tab_index(0)
                    .h(px(28.))
                    .px(px(6.))
                    .rounded(px(7.))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.muted_fill().opacity(0.6)))
                    .focus_visible(|s| s.border_1().border_color(theme.accent))
                    .child(
                        icons::icon(icons::DITHER_MONITOR)
                            .size(px(14.))
                            .text_color(tint),
                    )
                    .when(mode != AccessMode::Off, |el| {
                        el.child(
                            div()
                                .text_size(crate::typography::text_xs())
                                .text_color(tint)
                                .child(if mode == AccessMode::Once {
                                    "Once"
                                } else {
                                    "On"
                                }),
                        )
                    })
                    .tip(label)
                    .on_click(cx.listener(|composer, _, _, cx| {
                        composer.desktop.open = !composer.desktop.open;
                        cx.notify();
                    }))
                    .on_key_down(cx.listener(|composer, event: &KeyDownEvent, _, cx| {
                        match event.keystroke.key.as_str() {
                            "enter" | "space" => {
                                composer.desktop.open = !composer.desktop.open;
                                cx.stop_propagation();
                                cx.notify();
                            }
                            "escape" => {
                                composer.desktop.open = false;
                                cx.stop_propagation();
                                cx.notify();
                            }
                            _ => {}
                        }
                    })),
            )
            .when(self.desktop.open, |view| {
                let popup = theme.for_popup();
                let mut menu = crate::popover::popover_card(&popup)
                    .id("computer-access-menu")
                    .w(px(300.))
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .on_mouse_down_out(cx.listener(|composer, _, _, cx| {
                        composer.desktop.open = false;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .px(px(10.))
                            .py(px(8.))
                            .text_size(crate::typography::text_xs())
                            .text_color(popup.text_muted)
                            .child("Computer access"),
                    );
                for (index, choice, title, description) in [
                    (
                        0_usize,
                        AccessMode::Off,
                        "Off",
                        "No desktop observation or actions.",
                    ),
                    (
                        1,
                        AccessMode::Once,
                        "Next message",
                        "Access for the next agent turn only.",
                    ),
                    (
                        2,
                        AccessMode::Chat,
                        "Keep enabled in this chat",
                        "Allow desktop tasks until you turn it off.",
                    ),
                ] {
                    let available = !self.desktop.busy
                        && self.desktop.key.is_some()
                        && (choice == AccessMode::Off || self.desktop.loaded);
                    menu = menu.child(
                        crate::popover::menu_row_nav(
                            &popup,
                            mode == choice,
                            false,
                            format!("computer-access-{index}"),
                        )
                        .id(("computer-access-choice", index))
                        .role(Role::Button)
                        .aria_label(title)
                        .when(!available, |el| {
                            el.aria_description(
                                "Wait for computer access to finish loading or saving",
                            )
                        })
                        .tab_index(if available { 0 } else { -1 })
                        .opacity(if available { 1. } else { 0.45 })
                        .h(px(48.))
                        .child(
                            div().flex().flex_col().child(title).child(
                                div()
                                    .text_size(crate::typography::text_xs())
                                    .text_color(popup.text_muted)
                                    .child(description),
                            ),
                        )
                        .on_click(cx.listener(move |composer, _, _, cx| {
                            if available {
                                composer.desktop.open = false;
                                composer.desktop_request(Some(choice), cx);
                            }
                        }))
                        .on_key_down(cx.listener(
                            move |composer, event: &KeyDownEvent, _, cx| {
                                if available
                                    && matches!(event.keystroke.key.as_str(), "enter" | "space")
                                {
                                    composer.desktop.open = false;
                                    composer.desktop_request(Some(choice), cx);
                                    cx.stop_propagation();
                                }
                            },
                        )),
                    );
                }
                if self.desktop.key.is_none() {
                    menu = menu.child(
                        div()
                            .px(px(10.))
                            .py(px(8.))
                            .text_size(crate::typography::text_xs())
                            .text_color(popup.text_muted)
                            .child("Connect to a computer to choose access."),
                    );
                }
                menu = menu.child(
                    crate::popover::menu_row_nav(&popup, false, false, "computer-open-settings")
                        .id("computer-open-settings")
                        .role(Role::Button)
                        .aria_label("Computer use settings")
                        .tab_index(0)
                        .child("Computer use settings…")
                        .on_click(cx.listener(|composer, _, _, cx| {
                            composer.desktop.open = false;
                            cx.emit(ComposerEvent::WorkspaceCommand(
                                WorkspaceCommand::ComputerUse,
                            ));
                        }))
                        .on_key_down(cx.listener(|composer, event: &KeyDownEvent, _, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                composer.desktop.open = false;
                                cx.emit(ComposerEvent::WorkspaceCommand(
                                    WorkspaceCommand::ComputerUse,
                                ));
                                cx.stop_propagation();
                            }
                        })),
                );
                view.child(crate::popover::anchored_menu_above(
                    "computer-access-popup",
                    menu.into_any_element(),
                    None,
                ))
            })
            .into_any_element()
    }
}
