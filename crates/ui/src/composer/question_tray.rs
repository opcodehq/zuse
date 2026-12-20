//! The question and its options in a tray docked on the composer, which takes
//! the typed answer.
use super::*;
use crate::localization::message as tr;
use crate::question_card;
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
        let multi_hint = question
            .multi_select
            .then(|| SharedString::from(tr(cx, msg::chat::question_card_multiple_choice_hint)));

        // Header: a quiet eyebrow with step dots, then the question itself.
        // Drawn from the same pieces as the answered card, so answering can
        // move this tray into it in place (`question_card`).
        let label = question.header.trim().to_owned();
        let show_label = !label.is_empty() && label != question.question.trim();
        let eyebrow = question_card::eyebrow(
            show_label.then(|| SharedString::from(label.clone())),
            wizard.page,
            count,
            &theme,
        );

        let look = question_card::Look::tray(CONTEXT_TRAY_TUCK, &theme);
        let prompt = question_card::prompt(&look, question.question.clone().into())
            .id("question-tray-description")
            .overflow_y_scroll();

        // Options: plain rows on the tray; the pick gets an accent tint and
        // check. The fixed key column starts every label on the same x. Their
        // laid-out heights are kept so an answer can collapse them.
        let heights = self.question_row_heights.clone();
        let mut options = div()
            .on_children_prepainted(move |bounds, _, _| {
                *heights.borrow_mut() = bounds.iter().map(|b| f32::from(b.size.height)).collect();
            })
            .id("question-options")
            .flex()
            .flex_col()
            .max_h(px(question_card::OPTIONS_MAX_H))
            .overflow_y_scroll();
        for (index, option) in question.options.iter().enumerate() {
            let picked = wizard.is_picked(index);
            let badge = question_card::badge(
                if picked {
                    question_card::Badge::Picked(index)
                } else {
                    question_card::Badge::Key(index)
                },
                &look,
            );
            let row = question_card::option_row(
                &look,
                badge,
                option.clone().into(),
                if picked {
                    theme.text_strong
                } else {
                    look.label_color
                },
            )
            .when(picked, |row| row.font_weight(gpui::FontWeight::MEDIUM))
            .id(("question-option", index))
            .debug_selector(move || format!("question-option-{index}"))
            .role(if question.multi_select {
                Role::CheckBox
            } else {
                Role::RadioButton
            })
            .aria_label(SharedString::from(option.clone()))
            .aria_selected(picked)
            .cursor_pointer()
            .map(|row| {
                if picked {
                    row.bg(accent.opacity(0.14))
                        .hover(move |d| d.bg(accent.opacity(0.2)))
                } else {
                    row.hover(|d| d.bg(crate::theme::ink(0.05)))
                }
            })
            .on_click(cx.listener(move |this, _, _, cx| this.wizard_select(index, cx)));
            options = options.child(div().when(index > 0, |d| d.pt(px(look.row_gap))).child(row));
        }

        // The tray runs under the composer's rounded top edge, like the
        // context and queue trays.
        let tray = question_card::card_frame(&look)
            .mx(px(tray_inset(
                self.last_available_width.unwrap_or(COMPOSER_MAX_WIDTH) - 2. * COMPOSER_OUTER_PAD,
            )))
            .child(
                div()
                    .flex()
                    .flex_col()
                    // Labels share the option badges' left edge.
                    .pl(px(look.text_inset))
                    .children(eyebrow.map(|row| row.pb(px(question_card::NOTE_GAP))))
                    .child(prompt)
                    .when_some(multi_hint.clone(), |section, hint| {
                        section.child(
                            question_card::note(hint, &theme).pt(px(question_card::NOTE_GAP)),
                        )
                    }),
            )
            .when(picks > 0, |tray| {
                tray.child(div().pt(px(look.section_gap)).child(options))
            });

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
        // Where the tray is drawn: an answer's move starts there.
        let open_card = self.open_card_bounds.clone();
        div()
            .on_children_prepainted(move |bounds, _, _| open_card.set(bounds.first().copied()))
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
