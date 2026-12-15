//! The question and its options in a tray docked on the composer, which takes
//! the typed answer.
use super::*;
use crate::localization::message as tr;
use zuse_i18n::messages as msg;
impl Composer {
    pub(super) fn render_question_composer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let Some(wizard) = self.wizard.clone() else {
            return gpui::Empty.into_any_element();
        };
        let Some(question) = wizard.current().cloned() else {
            return gpui::Empty.into_any_element();
        };
        let theme = Theme::of(cx).clone();
        let secret = self.private_question();
        if secret {
            self.prepare_private_input(window, cx);
        }
        let editor = if secret {
            self.private_input
                .as_ref()
                .unwrap()
                .1
                .clone()
                .into_any_element()
        } else {
            let cap = TEXTAREA_MAX - TEXTAREA_PAD_V;
            self.input.update(cx, |input, _| {
                input.viewport_height = Some(cap);
                input.settled_viewport_height = Some(cap);
                input.resizing = false;
                input.overflow_top_padding = 0.;
            });
            self.input.clone().into_any_element()
        };
        let empty = if secret {
            self.private_input
                .as_ref()
                .unwrap()
                .1
                .read(cx)
                .value(cx)
                .is_empty()
        } else {
            self.input.read(cx).is_empty()
        };
        let can_submit = if secret {
            !empty
        } else {
            !empty || wizard.page_has_pick() || question.multiline
        };
        let picks = question.options.len();
        let accent = crate::popover::action_fill(&theme);
        let count = wizard.questions.len();

        // Header: a quiet eyebrow with step dots, then the question itself.
        let label = question.header.trim().to_owned();
        let show_label = !label.is_empty() && label != question.question.trim();
        let paged = count > 1;
        let eyebrow = (show_label || paged).then(|| {
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(11.))
                .line_height(px(16.))
                .text_color(theme.text_muted)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .when(show_label, |d| d.child(label.clone())),
                )
                .when(paged, |row| {
                    row.child(
                        div()
                            .flex()
                            .flex_none()
                            .gap(px(4.))
                            .children((0..count).map(|step| {
                                div()
                                    .h(px(4.))
                                    .w(px(if step == wizard.page { 14. } else { 4. }))
                                    .rounded_full()
                                    .bg(if step <= wizard.page {
                                        accent
                                    } else {
                                        crate::theme::ink(0.14)
                                    })
                            })),
                    )
                    .child(div().flex_none().child(wizard.counter()))
                })
        });

        let prompt = div()
            .id("question-tray-description")
            .min_w_0()
            .max_h(px(220.))
            .overflow_y_scroll()
            .text_size(px(14.))
            .line_height(px(21.))
            .text_color(theme.text_strong)
            .font_weight(gpui::FontWeight::MEDIUM)
            .child(question.question.clone());

        // Options: plain rows on the tray; the pick gets an accent tint and
        // check. The fixed key column starts every label on the same x.
        let mut options = div()
            .id("question-options")
            .flex()
            .flex_col()
            .gap(px(2.))
            .max_h(px(240.))
            .overflow_y_scroll();
        for (index, option) in question.options.iter().enumerate() {
            let picked = wizard.is_picked(index);
            let badge = div()
                .flex_none()
                .size(px(20.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .text_size(px(11.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text_faint)
                .map(|badge| {
                    if picked {
                        badge.bg(accent).child(
                            crate::icons::icon(crate::icons::CHECK)
                                .size(px(13.))
                                .text_color(crate::popover::action_text(&theme)),
                        )
                    } else {
                        badge.child((index + 1).to_string())
                    }
                });
            options = options.child(
                div()
                    .id(("question-option", index))
                    .debug_selector(move || format!("question-option-{index}"))
                    .role(if question.multi_select {
                        Role::CheckBox
                    } else {
                        Role::RadioButton
                    })
                    .aria_label(SharedString::from(option.clone()))
                    .aria_selected(picked)
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(10.))
                    .min_h(px(36.))
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(10.))
                    .cursor_pointer()
                    .map(|row| {
                        if picked {
                            row.bg(accent.opacity(0.14))
                                .hover(move |d| d.bg(accent.opacity(0.2)))
                        } else {
                            row.hover(|d| d.bg(crate::theme::ink(0.05)))
                        }
                    })
                    .child(badge)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(13.))
                            .line_height(px(19.))
                            .text_color(if picked {
                                theme.text_strong
                            } else {
                                theme.text
                            })
                            .when(picked, |d| d.font_weight(gpui::FontWeight::MEDIUM))
                            .child(option.clone()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.wizard_select(index, cx))),
            );
        }

        // The tray runs under the composer's rounded top edge, like the
        // context and queue trays.
        let tray = div()
            .mx(px(tray_inset(
                self.last_available_width.unwrap_or(COMPOSER_MAX_WIDTH) - 2. * COMPOSER_OUTER_PAD,
            )))
            .flex()
            .flex_col()
            .gap(px(10.))
            .px(px(12.))
            .pt(px(12.))
            .pb(px(10. + CONTEXT_TRAY_TUCK))
            .rounded_t(px(COMPOSER_RADIUS))
            .bg(context_tray_fill(&theme))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    // Labels share the option badges' left edge.
                    .px(px(10.))
                    .children(eyebrow)
                    .child(prompt)
                    .when(question.multi_select, |section| {
                        section.child(
                            div()
                                .text_size(px(11.))
                                .line_height(px(16.))
                                .text_color(theme.text_muted)
                                .child(tr(cx, msg::chat::question_card_multiple_choice_hint)),
                        )
                    }),
            )
            .when(picks > 0, |tray| tray.child(options));

        let title = if secret {
            "Approve and use"
        } else if wizard.page + 1 == wizard.questions.len() {
            "Submit answer"
        } else {
            "Continue"
        };
        let hint = if secret {
            "Private · used once · kept out of chat".to_owned()
        } else if picks > 1 {
            format!(
                "Press 1–{} to choose, or type your own answer",
                picks.min(9)
            )
        } else if picks == 1 {
            "Press 1 to choose, or type your own answer".to_owned()
        } else {
            "Type your answer".to_owned()
        };
        let submit = crate::popover::btn_primary(&theme, title)
            .id("question-send")
            .debug_selector(|| "question-send".into())
            .role(Role::Button)
            .aria_label(title)
            .flex_none()
            .text_size(px(12.))
            .when(!can_submit, |button| button.opacity(0.5).cursor_default())
            .on_click(cx.listener(move |this, _, _, cx| {
                if !can_submit {
                    return;
                }
                if secret {
                    this.submit_private_secret(false, cx);
                } else {
                    this.wizard_advance(cx);
                }
            }));
        let ghost = |label: &str, id: &'static str| {
            crate::popover::btn_ghost(&theme, label, id)
                .id(id)
                .debug_selector(move || id.into())
                .role(Role::Button)
                .flex_none()
                .text_size(px(12.))
        };
        let footer = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .pl(px(16.))
            .pr(px(8.))
            .pb(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.))
                    .text_color(theme.text_faint)
                    .child(hint),
            )
            .when(secret, |footer| {
                footer.child(
                    ghost(&tr(cx, msg::projects::masters_decline), "question-decline").on_click(
                        cx.listener(|this, _, _, cx| this.submit_private_secret(true, cx)),
                    ),
                )
            })
            .when(wizard.page > 0, |footer| {
                footer.child(
                    ghost(&tr(cx, msg::chat::checkpoints_back), "question-previous")
                        .on_click(cx.listener(|this, _, _, cx| this.wizard_back(cx))),
                )
            })
            .child(submit);
        // The composer itself takes the typed answer.
        let card = div()
            .flex()
            .flex_col()
            .w_full()
            .rounded(px(COMPOSER_RADIUS))
            .border_1()
            .border_color(theme.composer_glass_border())
            .bg(if theme.is_frost() {
                theme.composer_glass_bg()
            } else {
                crate::theme::flatten(theme.composer_glass_bg(), theme.bg)
            })
            .child(
                div()
                    .min_h(px(44.))
                    .px(px(16.))
                    .pt(px(12.))
                    .pb(px(8.))
                    .child(editor),
            )
            .child(footer);
        div()
            .track_focus(&self.wizard_focus)
            .on_key_down(
                cx.listener(|this, event, window, cx| this.on_wizard_key(event, window, cx)),
            )
            .flex()
            .flex_col()
            .w_full()
            .child(tray)
            .child(div().mt(px(-CONTEXT_TRAY_TUCK)).child(if theme.is_frost() {
                crate::frost::floating_glass(COMPOSER_RADIUS, 20., card).into_any_element()
            } else {
                card.into_any_element()
            }))
            .into_any_element()
    }
}
