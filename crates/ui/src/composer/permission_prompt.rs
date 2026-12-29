//! The same compact permission surface as the reference permission-card.
use super::*;
use crate::localization::message as tr;
use crate::{icons, popover};
use zuse_i18n::messages as msg;
use zuse_protocol::UserInputQuestion;
use zuse_protocol::permission::GrantChoice;
use zuse_viewport::privacy::with_dots;

/// What a lasting answer to `question` can cover, the suggested one first.
fn lasting_choices(question: &UserInputQuestion) -> Vec<GrantChoice> {
    let Some(prompt) = question
        .approval_prompt
        .as_ref()
        .filter(|prompt| prompt.persistent_allowed)
    else {
        return Vec::new();
    };
    // An older engine sends no choices and saves only the exact action.
    let mut choices = if prompt.choices.is_empty() {
        vec![GrantChoice::exact()]
    } else {
        prompt.choices.clone()
    };
    choices.retain(|choice| {
        question.options.contains(&choice.chat_label)
            || question.options.contains(&choice.project_label)
    });
    choices
}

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
        let (headline, detail) = prompt.action.card(&question.header, &question.question);
        if !inline && self.input.focus_handle(cx).is_focused(window) {
            window.focus(&self.permission_focus, cx);
        }
        let allow = prompt.allow_label.clone();
        let deny = prompt.deny_label.clone();
        let choices = lasting_choices(&question);
        let picked = self
            .permission_choice
            .as_ref()
            .filter(|(id, index)| *id == question.id && *index < choices.len())
            .map_or(0, |(_, index)| *index);
        let queue = wizard.questions.len().saturating_sub(wizard.page);
        // A list left open for an earlier question would swallow this one's
        // first click and its keys.
        if self
            .permission_menu
            .get()
            .is_some_and(|(asked, _)| *asked != question.id)
        {
            self.permission_menu = Default::default();
        }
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
            popover::btn_primary(&theme, &tr(cx, msg::chat::permission_card_allow_once))
                .flex()
                .items_center()
                .h(px(28.))
                .text_size(px(11.))
        };
        let outer = px(if inline { 16. } else { 6. });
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
                if this.on_permission_menu_key(event, cx) {
                    cx.stop_propagation();
                    return;
                }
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
                            .child(SensitiveText::new(headline)),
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
                            .child(SensitiveText::new(detail.clone())),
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
                                let shown = |text| with_dots(text, cx);
                                let (title, detail) = (shown(&title), shown(&detail));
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
        } else if !detail.trim().is_empty() {
            card = card.child(
                div()
                    .id("permission-request-detail")
                    .mt(px(4.))
                    .max_h(px(128.))
                    .overflow_y_scroll()
                    .font_family(theme.font_mono.clone())
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .text_color(theme.text_muted)
                    .child(SensitiveText::new(detail)),
            );
        }
        let answers = {
            let segment = |id: &'static str, label: String, last: bool| {
                popover::btn_ghost(&theme, &label, id)
                    .id(id)
                    .role(Role::Button)
                    .tab_index(0)
                    .h(px(28.))
                    .px(px(12.))
                    .py(px(4.))
                    .text_size(px(11.))
                    .map(secondary)
                    .bg(theme.muted_fill())
                    .rounded(px(2.))
                    .when(last, |button| button.rounded_r(outer))
            };
            let choice = choices.get(picked);
            let offered = |label: &String| question.options.contains(label);
            let chat = choice.filter(|choice| offered(&choice.chat_label));
            let project = choice.filter(|choice| offered(&choice.project_label));
            let alone = chat.is_none() && project.is_none();
            div()
                .flex()
                .items_center()
                .gap(px(2.))
                .child(
                    primary
                        .id("permission-allow-once")
                        .role(Role::Button)
                        .tab_index(0)
                        .rounded_l(outer)
                        .rounded_r(if alone { outer } else { px(2.) })
                        .tip("⌘ / Ctrl + Enter".to_owned())
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.answer_permission(&allow, cx)),
                        ),
                )
                .children(chat.map(|choice| {
                    let answer = choice.chat_label.clone();
                    segment(
                        "permission-allow-chat",
                        tr(cx, msg::native::permission_this_chat),
                        project.is_none(),
                    )
                    .aria_label(with_dots(&answer, cx))
                    .tip(with_dots(&answer, cx))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.answer_permission(&answer, cx)),
                    )
                }))
                .children(project.map(|choice| {
                    let answer = choice.project_label.clone();
                    segment(
                        "permission-allow-project",
                        tr(cx, msg::native::permission_always),
                        true,
                    )
                    .aria_label(with_dots(&answer, cx))
                    .tip(with_dots(&answer, cx))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.answer_permission(&answer, cx)),
                    )
                }))
        };
        card.child(
            div()
                .mt(px(12.))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .when(choices.len() > 1, |row| {
                    row.child(self.render_permission_scope(
                        &question.id,
                        &choices,
                        picked,
                        &theme,
                        cx,
                    ))
                })
                .when(!inline, |row| row.child(div().flex_1()))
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
                .child(answers),
        )
        .into_any_element()
    }
    fn close_permission_menu(&mut self, cx: &mut Context<Self>) {
        if self.permission_menu.begin_close() {
            popover::reap_popup(cx, |this: &mut Self| &mut this.permission_menu);
        }
        cx.notify();
    }
    /// Keys of the open list. False when it isn't open or wants none of them.
    fn on_permission_menu_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let count = self
            .wizard
            .as_ref()
            .or(self.intern_prompt.wizard.as_ref())
            .and_then(|wizard| wizard.current())
            .map_or(0, |question| lasting_choices(question).len());
        let modifiers = event.keystroke.modifiers;
        let Some((question, active)) = self.permission_menu.open_mut() else {
            return false;
        };
        match event.keystroke.key.as_str() {
            "escape" => self.close_permission_menu(cx),
            key @ ("up" | "down") => {
                let step = if key == "up" { -1 } else { 1 };
                *active = popover::menu_step(Some(*active), count, step).unwrap_or(0);
                cx.notify();
            }
            "enter" if !modifiers.platform && !modifiers.control && !event.is_held => {
                self.permission_choice = Some((question.clone(), *active));
                self.close_permission_menu(cx);
            }
            _ => return false,
        }
        true
    }
    /// Names what "This chat" and "Always" cover, and opens the other choices.
    fn render_permission_scope(
        &self,
        question: &str,
        choices: &[GrantChoice],
        picked: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let open = self.permission_menu.is_open();
        let label = with_dots(&choices[picked].label, cx);
        let tip = tr(cx, msg::native::permission_scope_tip);
        let trigger = div()
            .id("permission-scope")
            .debug_selector(|| "permission-scope".into())
            .role(Role::ComboBox)
            .aria_label(label.clone())
            .aria_expanded(open)
            .tab_index(0)
            .flex()
            .items_center()
            .gap(px(4.))
            .h(px(28.))
            .ml(px(-6.))
            .px(px(6.))
            .max_w(px(360.))
            .rounded(px(6.))
            .text_size(px(11.))
            .text_color(theme.text_muted)
            .cursor_pointer()
            .when(open, |view| view.bg(theme.element_hover))
            .hover(|style| style.bg(theme.element_hover))
            .when(!open, |view| view.tip(tip))
            .child(div().min_w_0().truncate().child(label))
            .child(
                icons::icon(icons::ALT_ARROW_DOWN)
                    .flex_none()
                    .size(px(12.))
                    .text_color(theme.text_muted),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.permission_menu.note_trigger_press()),
            )
            .on_click(cx.listener({
                let question = question.to_owned();
                move |this, _, window, cx| {
                    if !this.permission_menu.take_press_was_open() {
                        this.permission_menu.open((question.clone(), picked));
                        // The card moves through the rows.
                        window.focus(&this.permission_focus, cx);
                        cx.notify();
                    }
                }
            }));
        let menu = self
            .permission_menu
            .get()
            .filter(|(asked, _)| asked == question)
            .map(|(_, active)| {
                let theme = theme.for_popup();
                let menu = popover::popover_card(&theme)
                    .id("permission-menu")
                    .debug_selector(|| "permission-menu".into())
                    .role(Role::ListBox)
                    .min_w(px(200.))
                    .max_w(px(420.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_permission_menu(cx)))
                    .children(choices.iter().enumerate().map(|(index, choice)| {
                        let question = question.to_owned();
                        let label = with_dots(&choice.label, cx);
                        popover::menu_row_nav(
                            &theme,
                            false,
                            index == *active,
                            format!("permission-menu-{index}"),
                        )
                        .id(("permission-menu-row", index))
                        .debug_selector(move || format!("permission-menu-{index}"))
                        .role(Role::ListBoxOption)
                        .aria_label(label.clone())
                        .aria_selected(index == picked)
                        .text_size(px(12.))
                        .child(
                            div()
                                .flex_none()
                                .size(px(14.))
                                .when(index == picked, |slot| {
                                    slot.child(
                                        icons::icon(icons::CHECK)
                                            .size(px(14.))
                                            .text_color(theme.text),
                                    )
                                }),
                        )
                        .child(div().min_w_0().truncate().child(label))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.permission_choice = Some((question.clone(), index));
                            this.close_permission_menu(cx);
                        }))
                    }));
                popover::anchored_menu_above(
                    "permission-menu-popup",
                    menu.into_any_element(),
                    self.permission_menu.closing_since(),
                )
            });
        div().relative().min_w_0().child(trigger).children(menu)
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
