//! The same compact permission surface as the reference permission-card.
use super::*;
use crate::localization::message as tr;
use crate::popover;
use zuse_i18n::messages as msg;
use zuse_protocol::permission::{ALLOW_CHAT, ALLOW_PROJECT, PermissionAction};

impl Composer {
    pub(super) fn render_permission_prompt(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let inline = self.wizard.is_none();
        let wizard = self
            .wizard
            .as_ref()
            .or(self.intern_prompt.wizard.as_ref())
            .unwrap();
        let question = wizard.current().unwrap().clone();
        let prompt = question.approval_prompt.as_ref().unwrap();
        let theme = Theme::of(cx).clone();
        let reason = prompt.reason.clone();
        let (headline, detail) = if let Some(title) = &prompt.title {
            (title.clone(), prompt.action.detail().to_owned())
        } else if matches!(prompt.action, PermissionAction::Other { .. }) {
            (question.header.clone(), question.question.clone())
        } else {
            (prompt.action.headline(), prompt.action.detail().to_owned())
        };
        if !inline && self.input.focus_handle(cx).is_focused(window) {
            window.focus(&self.permission_focus, cx);
        }
        let allow = prompt.allow_label.clone();
        let deny = prompt.deny_label.clone();
        let can_chat =
            prompt.persistent_allowed && question.options.iter().any(|label| label == ALLOW_CHAT);
        let can_project = prompt.persistent_allowed
            && question.options.iter().any(|label| label == ALLOW_PROJECT);
        let queue = wizard.questions.len().saturating_sub(wizard.page);
        let secondary = |button: gpui::Stateful<gpui::Div>| {
            button.when(inline, |button| {
                button
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(px(32.))
                    .px(px(13.))
                    .rounded_full()
                    .bg(theme.muted_fill())
                    .text_size(px(12.))
                    .text_color(theme.text)
                    .hover(|s| s.bg(theme.element_hover))
            })
        };
        let primary = if inline {
            intern_prompt::send_button(&theme, allow.clone())
                .h(px(32.))
                .text_size(px(12.))
        } else {
            popover::btn_primary(&theme, "Allow once").text_size(px(11.))
        };
        let mut card = div()
            .id("tool-approval-card")
            .role(Role::Group)
            .aria_label(headline.clone())
            .when(self.permission_inspector.is_none(), |view| {
                view.track_focus(&self.permission_focus)
            })
            .w_full()
            .rounded(px(12.))
            .p(px(12.))
            .border_1()
            .border_color(theme.border.opacity(0.7))
            .bg(theme.surface_card)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                let prompt = this
                    .wizard
                    .as_ref()
                    .or(this.intern_prompt.wizard.as_ref())
                    .and_then(|wizard| wizard.current())
                    .and_then(|question| question.approval_prompt.as_ref());
                let answer = match prompt {
                    Some(prompt) if event.keystroke.key == "escape" => {
                        Some(prompt.deny_label.clone())
                    }
                    Some(prompt)
                        if event.keystroke.key == "enter"
                            && (event.keystroke.modifiers.platform
                                || event.keystroke.modifiers.control) =>
                    {
                        Some(prompt.allow_label.clone())
                    }
                    _ => None,
                };
                if let Some(answer) = answer {
                    this.answer_permission(&answer, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .when(!inline, |d| d.truncate())
                            .text_size(px(13.))
                            .line_height(px(20.))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text_strong)
                            .child(headline),
                    )
                    .when(queue > 1, |row| {
                        row.child(
                            div()
                                .rounded_full()
                                .px(px(8.))
                                .py(px(2.))
                                .text_size(px(10.))
                                .bg(theme.muted_fill())
                                .text_color(theme.text_muted)
                                .child(format!("+{} more", queue - 1)),
                        )
                    }),
            );
        if let Some(reason) = reason {
            card = card.child(
                div()
                    .mt(px(4.))
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .text_color(theme.text_muted)
                    .child(reason),
            );
        }
        if inline {
            // Keep the action and choices together even for a long command.
            // The full, unmodified request stays available before approval.
            if !detail.trim().is_empty() {
                let title = question.header.clone();
                card = card
                    .child(
                        div()
                            .id("permission-request-detail")
                            .mt(px(4.))
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .text_color(theme.text_muted)
                            .line_clamp(2)
                            .child(detail.clone()),
                    )
                    .child(
                        div()
                            .id("permission-view-request")
                            .role(Role::Button)
                            .tab_index(0)
                            .mt(px(4.))
                            .text_size(px(12.))
                            .text_color(theme.text)
                            .cursor_pointer()
                            .hover(|s| s.underline())
                            .child("View full request")
                            .on_click(move |_, window, cx| {
                                let _ = window.prompt(
                                    gpui::PromptLevel::Info,
                                    &title,
                                    Some(&detail),
                                    &["Close"],
                                    cx,
                                );
                            }),
                    );
            }
        } else if !detail.is_empty() {
            card = card.child(
                div()
                    .id("permission-request-detail")
                    .mt(px(8.))
                    .max_h(px(96.))
                    .overflow_y_scroll()
                    .rounded(px(6.))
                    .px(px(10.))
                    .py(px(6.))
                    .bg(theme.muted_fill().opacity(0.45))
                    .font_family(theme.font_mono.clone())
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .text_color(theme.text)
                    .child(detail),
            );
        }
        if !inline && !can_chat && !can_project {
            card = card.child(
                div()
                    .mt(px(6.))
                    .text_size(px(10.))
                    .line_height(px(16.))
                    .text_color(theme.text_muted)
                    .child(tr(
                        cx,
                        msg::native::only_allow_once_is_available_for_this_request,
                    )),
            );
        }
        card.child(
            div()
                .mt(px(10.))
                .flex()
                .flex_wrap()
                .items_center()
                .justify_end()
                .gap(px(if inline { 7. } else { 4. }))
                .child(
                    popover::btn_ghost(
                        &theme,
                        &tr(cx, msg::chat::browser_pane_deny),
                        "permission-deny",
                    )
                    .id("permission-deny")
                    .role(Role::Button)
                    .aria_label(tr(cx, msg::native::deny_this_action))
                    .tab_index(0)
                    .h(px(28.))
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .text_size(px(11.))
                    .map(secondary)
                    .tip("Escape".to_owned())
                    .on_click(cx.listener(move |this, _, _, cx| this.answer_permission(&deny, cx))),
                )
                .when(!inline || can_chat, |row| {
                    row.child(
                        popover::btn_ghost(
                            &theme,
                            &tr(cx, msg::native::allow_for_this_chat),
                            "permission-allow-chat",
                        )
                        .id("permission-allow-chat")
                        .role(Role::Button)
                        .tab_index(0)
                        .h(px(28.))
                        .px(px(8.))
                        .py(px(4.))
                        .rounded(px(6.))
                        .text_size(px(11.))
                        .map(secondary)
                        .when(!can_chat, |view| view.opacity(0.4))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if can_chat {
                                this.answer_permission(ALLOW_CHAT, cx);
                            }
                        })),
                    )
                })
                .when(!inline || can_project, |row| {
                    row.child(
                        popover::btn_ghost(
                            &theme,
                            &tr(cx, msg::chat::permission_card_always_allow),
                            "permission-allow-project",
                        )
                        .id("permission-allow-project")
                        .role(Role::Button)
                        .aria_label(tr(cx, msg::native::always_allow_in_this_project))
                        .tab_index(0)
                        .h(px(28.))
                        .px(px(8.))
                        .py(px(4.))
                        .rounded(px(6.))
                        .text_size(px(11.))
                        .map(secondary)
                        .when(!can_project, |view| view.opacity(0.4))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if can_project {
                                this.answer_permission(ALLOW_PROJECT, cx);
                            }
                        })),
                    )
                })
                .child(
                    primary
                        .id("permission-allow-once")
                        .role(Role::Button)
                        .tab_index(0)
                        .ml(px(4.))
                        .tip("⌘ / Ctrl + Enter".to_owned())
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.answer_permission(&allow, cx)),
                        ),
                ),
        )
        .into_any_element()
    }
    pub(super) fn answer_permission(&mut self, label: &str, cx: &mut Context<Self>) {
        let index = self
            .wizard
            .as_ref()
            .or(self.intern_prompt.wizard.as_ref())
            .and_then(|wizard| wizard.current())
            .and_then(|question| question.options.iter().position(|option| option == label));
        let Some(index) = index else {
            return;
        };
        if self.wizard.is_none() {
            self.pick_intern_option(index, cx);
            return;
        }
        self.advance_task = None;
        self.input.update(cx, |input, cx| input.set_text("", cx));
        if let Some(wizard) = self.wizard.as_mut() {
            let _ = wizard.select(index);
        }
        self.wizard_advance(cx);
    }
}
