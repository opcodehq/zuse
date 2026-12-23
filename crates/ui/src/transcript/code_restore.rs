//! A reply's Restore menu, beside Fork, and the row a restore leaves in the
//! transcript. The engine says whether the code can go back to the reply;
//! the shell asks for confirmation (`shell/code_restore.rs`).
use super::*;
use crate::localization::message as tr;
use zuse_i18n::messages as msg;
use zuse_protocol::code_restore::CodeRestoreStatus;

/// What the person asked to restore.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeRestoreRequest {
    pub chat_id: String,
    /// A reply, or the row of the restore to undo.
    pub message_id: String,
    /// Continue in a new tab whose conversation ends at the reply.
    pub fork: bool,
    /// `message_id` is a restore's row: whether that one was itself an undo.
    pub undoes: Option<bool>,
}

/// The open Restore menu: its reply, the highlight, and the engine's answer
/// once it is in.
pub(super) struct RestoreMenu {
    pub(super) entry_id: SharedString,
    chat_id: String,
    active: Option<usize>,
    status: Option<CodeRestoreStatus>,
}

/// The engine's own words, or a plain sentence when it predates this.
pub(crate) fn restore_error(error: impl std::fmt::Display, cx: &gpui::App) -> SharedString {
    let text = error.to_string();
    let lower = text.to_lowercase();
    if lower.contains("unknown method") || lower.contains("not supported") {
        tr(cx, msg::native::code_restore_old_device).into()
    } else {
        text.into()
    }
}

impl Transcript {
    fn toggle_restore_menu(
        &mut self,
        entry_id: SharedString,
        chat_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.restore_menu.take_press_was_open() {
            self.close_restore_menu(cx);
            return;
        }
        let (engine, device) = {
            let state = self.state.read(cx);
            let device = state
                .chats
                .iter()
                .find(|chat| chat.id == chat_id)
                .map(|chat| chat.device_id.clone());
            (state.engine().cloned(), device)
        };
        let params = serde_json::json!({
            "chatId": chat_id,
            "messageId": entry_id.as_ref(),
            "targetDeviceId": device,
        });
        self.restore_menu.open(RestoreMenu {
            entry_id: entry_id.clone(),
            chat_id,
            active: Some(0),
            status: None,
        });
        window.focus(&self.restore_menu_focus, cx);
        cx.notify();
        let Some(engine) = engine else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let answer = engine
                .client()
                .call_as::<CodeRestoreStatus>(zuse_protocol::methods::GET_CODE_RESTORE, params)
                .await;
            let _ = this.update(cx, |this, cx| {
                let status = answer.unwrap_or_else(|error| CodeRestoreStatus {
                    unavailable: Some(restore_error(error, cx).to_string()),
                });
                if let Some(menu) = this.restore_menu.open_mut()
                    && menu.entry_id == entry_id
                {
                    menu.status = Some(status);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn close_restore_menu(&mut self, cx: &mut Context<Self>) {
        if self.restore_menu.begin_close() {
            crate::popover::reap_popup(cx, |this: &mut Self| &mut this.restore_menu);
            cx.notify();
        }
    }

    fn restore_menu_key(&mut self, event: &gpui::KeyDownEvent, cx: &mut Context<Self>) {
        use crate::popover::MenuKey;
        let Some(menu) = self.restore_menu.open_mut() else {
            return;
        };
        match crate::popover::classify_key(
            &event.keystroke.key,
            event.keystroke.modifiers.platform,
            event.keystroke.modifiers.control,
        ) {
            MenuKey::Escape => self.close_restore_menu(cx),
            MenuKey::Up => menu.active = crate::popover::menu_step(menu.active, 2, -1),
            MenuKey::Down => menu.active = crate::popover::menu_step(menu.active, 2, 1),
            MenuKey::Enter => {
                if let Some(index) = menu.active {
                    self.dispatch_restore_menu(index == 1, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn dispatch_restore_menu(&mut self, fork: bool, cx: &mut Context<Self>) {
        let Some(menu) = self.restore_menu.as_open() else {
            return;
        };
        let ready = |status: &CodeRestoreStatus| status.unavailable.is_none();
        if !menu.status.as_ref().is_some_and(ready) {
            return;
        }
        let request = CodeRestoreRequest {
            chat_id: menu.chat_id.clone(),
            message_id: menu.entry_id.to_string(),
            fork,
            undoes: None,
        };
        self.close_restore_menu(cx);
        cx.emit(TranscriptEvent::RestoreCode(request));
    }

    fn render_restore_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.restore_menu.get()?;
        let theme = Theme::of(cx).for_popup();
        let reason = menu
            .status
            .as_ref()
            .and_then(|status| status.unavailable.clone());
        let ready = menu.status.is_some() && reason.is_none();
        let mut card = crate::popover::popover_card(&theme)
            .id("transcript-restore-menu-card")
            .debug_selector(|| "transcript-restore-menu".into())
            .track_focus(&self.restore_menu_focus)
            .role(gpui::Role::Menu)
            .aria_label(tr(cx, msg::native::code_restore))
            .w(px(256.0))
            .flex()
            .flex_col()
            .on_key_down(cx.listener(|this, event, _, cx| this.restore_menu_key(event, cx)))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_restore_menu(cx)))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation());
        let rows = [
            (
                crate::icons::RESTORE,
                tr(cx, msg::native::code_restore_here),
            ),
            (crate::icons::FORK, tr(cx, msg::native::code_restore_fork)),
        ];
        for (index, (glyph, label)) in rows.into_iter().enumerate() {
            let id = SharedString::from(format!("transcript-restore-menu-{index}"));
            let active = ready && menu.active == Some(index);
            card = card.child(
                crate::popover::menu_row(&theme, active, id.clone())
                    .id(id)
                    .role(gpui::Role::MenuItem)
                    .aria_label(label.clone())
                    .when(!ready, |row| row.opacity(0.5).cursor_default())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.dispatch_restore_menu(index == 1, cx)
                    }))
                    .child(
                        crate::icons::icon(glyph)
                            .size(px(16.0))
                            .flex_none()
                            .text_color(theme.text_muted),
                    )
                    .child(label),
            );
        }
        let card = card.children(reason.map(|reason| {
            div()
                .px(px(8.0))
                .pt(px(4.0))
                .pb(px(6.0))
                .text_size(crate::typography::text_xs())
                .line_height(px(16.0))
                .text_color(theme.text_muted)
                .child(SharedString::from(reason))
        }));
        Some(crate::popover::anchored_menu_above(
            "transcript-restore-menu",
            card.into_any_element(),
            self.restore_menu.closing_since(),
        ))
    }

    /// The footer button beside Fork, with its menu while open.
    pub(super) fn restore_button(
        &self,
        entry_id: SharedString,
        chat_id: String,
        open: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fade_key = format!("restore-message-hover-{entry_id}");
        let label = tr(cx, msg::native::code_restore);
        let button = div()
            .id(SharedString::from(format!("restore-message-{entry_id}")))
            .debug_selector(|| "restore-message".into())
            .size(px(Theme::SPACE_MD * 2.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(Theme::CONTROL_RADIUS))
            .cursor_pointer()
            .role(gpui::Role::Button)
            .aria_label(label.clone())
            .bg(if open {
                crate::theme::ink(0.08)
            } else {
                motion::hover_blend(
                    &fade_key,
                    gpui::transparent_black(),
                    crate::theme::ink(0.08),
                )
            })
            .on_hover(motion::hover_listener(fade_key))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, _| this.restore_menu.note_trigger_press()),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.toggle_restore_menu(entry_id.clone(), chat_id.clone(), window, cx);
            }))
            .when(!open, |button| button.tip(label))
            .child(
                crate::icons::icon(crate::icons::RESTORE)
                    .size(px(14.0))
                    .text_color(if open { theme.text } else { theme.text_muted }),
            );
        div()
            .relative()
            .child(button)
            .children(open.then(|| self.render_restore_menu(cx)).flatten())
            .into_any_element()
    }

    /// "Code restored to the message from … · Undo". Only the newest restore
    /// still offers its Undo.
    pub(super) fn render_code_restored(
        &self,
        row: &Row,
        at: &SharedString,
        undone: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let newest = self
            .rows()
            .iter()
            .rev()
            .find(|other| matches!(other.kind, RowKind::CodeRestored { .. }))
            .is_some_and(|other| other.id == row.id);
        let label = if undone {
            tr(cx, msg::native::code_restore_undone)
        } else {
            let at = at.to_string();
            tr(cx, |l| msg::native::code_restore_done(l, at.as_str()))
        };
        let chat_id = self
            .chat_id
            .clone()
            .filter(|_| newest && self.doc_override.is_none());
        let undo = chat_id.map(|chat_id| {
            let request = CodeRestoreRequest {
                chat_id,
                message_id: row.entry_id.to_string(),
                fork: false,
                undoes: Some(undone),
            };
            let text = if undone {
                tr(cx, msg::native::code_restore_again)
            } else {
                tr(cx, msg::native::code_restore_undo)
            };
            div()
                .id(SharedString::from(format!("undo-{}", row.id)))
                .debug_selector(|| "undo-code-restore".into())
                .role(gpui::Role::Button)
                .aria_label(text.clone())
                .cursor_pointer()
                .underline()
                .hover(|undo| undo.text_color(theme.text))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(TranscriptEvent::RestoreCode(request.clone()));
                }))
                .child(text)
        });
        labeled_rule(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(label)
                .children(undo)
                .into_any_element(),
            theme,
        )
    }
}
