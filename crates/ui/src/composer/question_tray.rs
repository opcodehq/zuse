//! One card: the question and its options on top, the free-text answer below.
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
        let card_border = theme.composer_glass_border();

        // Eyebrow: the question's short label on the left, the pager on the
        // right, both sitting on the question text's left edge.
        let label = question.header.trim().to_owned();
        let show_label = !label.is_empty() && label != question.question.trim();
        let paged = wizard.questions.len() > 1;
        let eyebrow = (show_label || paged).then(|| {
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(18.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(11.))
                        .line_height(px(16.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.text_muted)
                        .when(show_label, |d| d.child(label.clone())),
                )
                .when(paged, |row| {
                    row.child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(2.))
                            .child(
                                crate::popover::btn_ghost(&theme, "‹", "question-previous")
                                    .id("question-previous")
                                    .debug_selector(|| "question-previous".into())
                                    .h(px(18.))
                                    .px(px(5.))
                                    .py_0()
                                    .when(wizard.page == 0, |d| d.opacity(0.3))
                                    .on_click(cx.listener(|this, _, _, cx| this.wizard_back(cx))),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .line_height(px(16.))
                                    .text_color(theme.text_muted)
                                    .child(format!(
                                        "{} of {}",
                                        wizard.page + 1,
                                        wizard.questions.len()
                                    )),
                            ),
                    )
                })
        });

        let prompt = div()
            .id("question-tray-description")
            .min_w_0()
            .max_h(px(140.))
            .overflow_y_scroll()
            .text_size(px(13.))
            .line_height(px(20.))
            .text_color(theme.text_strong)
            .font_weight(gpui::FontWeight::MEDIUM)
            .child(question.question.clone());

        // Options read as one grouped list: a single outline, hairlines
        // between rows, and a fixed key column so every label starts on the
        // same x.
        const OPTION_RADIUS: f32 = 10.;
        let mut options = div()
            .id("question-options")
            .flex()
            .flex_col()
            .max_h(px(240.))
            .overflow_y_scroll()
            .rounded(px(OPTION_RADIUS))
            .border_1()
            .border_color(card_border);
        for (index, option) in question.options.iter().enumerate() {
            let picked = wizard.is_picked(index);
            let first = index == 0;
            let last = index + 1 == picks;
            let badge = div()
                .flex_none()
                .size(px(18.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.))
                .text_size(px(10.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .map(|badge| {
                    if picked {
                        badge.bg(theme.solid).text_color(theme.on_solid).child("✓")
                    } else {
                        badge
                            .bg(theme.muted_fill())
                            .text_color(theme.text_muted)
                            .child((index + 1).to_string())
                    }
                });
            options = options.child(
                div()
                    .id(("question-option", index))
                    .debug_selector(move || format!("question-option-{index}"))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(10.))
                    .py(px(8.))
                    .cursor_pointer()
                    .when(!first, |row| row.border_t_1().border_color(card_border))
                    .when(first, |row| row.rounded_t(px(OPTION_RADIUS - 1.)))
                    .when(last, |row| row.rounded_b(px(OPTION_RADIUS - 1.)))
                    .map(|row| {
                        if picked {
                            row.bg(crate::theme::ink(0.06))
                        } else {
                            row.hover(|d| d.bg(crate::theme::ink(0.035)))
                        }
                    })
                    .child(badge)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(13.))
                            .line_height(px(18.))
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

        let questions = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .px(px(14.))
            .pt(px(12.))
            .pb(px(14.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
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
            .when(picks > 0, |section| section.child(options));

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
        let submit = {
            use crate::settings::widgets::{ActionTone, action_button};
            let face = if can_submit {
                action_button(&theme, ActionTone::Solid)
            } else {
                action_button(&theme, ActionTone::Filled)
                    .opacity(0.5)
                    .cursor_default()
            };
            face.id("question-send")
                .debug_selector(|| "question-send".into())
                .role(Role::Button)
                .aria_label(title)
                .flex_none()
                .min_h(px(26.))
                .px(px(10.))
                .py_0()
                .text_size(px(12.))
                .child(title)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !can_submit {
                        return;
                    }
                    if secret {
                        this.submit_private_secret(false, cx);
                    } else {
                        this.wizard_advance(cx);
                    }
                }))
        };
        let answer = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(14.))
            .pt(px(8.))
            .pb(px(10.))
            .child(div().min_h(px(36.)).child(editor))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.))
                            .text_color(theme.text_muted)
                            .child(hint),
                    )
                    .when(secret, |footer| {
                        footer.child(
                            crate::popover::btn_ghost(
                                &theme,
                                &tr(cx, msg::projects::masters_decline),
                                "question-decline",
                            )
                            .id("question-decline")
                            .on_click(
                                cx.listener(|this, _, _, cx| this.submit_private_secret(true, cx)),
                            ),
                        )
                    })
                    .child(submit),
            );

        let card = div()
            .flex()
            .flex_col()
            .w_full()
            .rounded(px(COMPOSER_RADIUS))
            .border_1()
            .border_color(card_border)
            .child(questions)
            .child(div().h(px(1.)).w_full().bg(card_border))
            .child(answer);
        let panel = div()
            .track_focus(&self.wizard_focus)
            .on_key_down(
                cx.listener(|this, event, window, cx| this.on_wizard_key(event, window, cx)),
            )
            .flex()
            .flex_col()
            .w_full()
            .child(crate::frost::floating_glass(COMPOSER_RADIUS, 20., card));
        panel.into_any_element()
    }
}
