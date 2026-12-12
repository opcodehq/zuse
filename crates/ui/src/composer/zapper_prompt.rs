use super::*;
use zuse_protocol::zappers::ZapperDecision;
use zuse_viewport::input::{Changed, Submitted, TextInput};

#[derive(Clone)]
pub(crate) struct ZapperDecisionAnswer {
    pub zapper_id: String,
    pub decision: ZapperDecision,
    pub answer: Option<String>,
}

impl EventEmitter<ZapperDecisionAnswer> for Composer {}

#[derive(Default)]
pub(super) struct Prompt {
    pub(super) wizard: Option<Wizard>,
    decision: Option<(String, ZapperDecision)>,
    dismissed: HashSet<String>,
    editor: Option<Entity<TextInput>>,
    custom: bool,
}

impl Prompt {
    pub(super) fn has_draft(&self, cx: &App) -> bool {
        self.wizard.as_ref().is_some_and(Wizard::holds_answers)
            || self
                .editor
                .as_ref()
                .is_some_and(|input| !input.read(cx).value(cx).is_empty())
    }

    fn reset_editor(&mut self) {
        self.editor = None;
        self.custom = false;
    }
}

type Pending = Option<(String, Vec<UserInputQuestion>)>;

impl Composer {
    pub(super) fn sync_zapper_prompt(&mut self, pending: Pending, cx: &App) -> Pending {
        let state = self.state.read(cx);
        if !state.selected_chat_is_zapper_coordinator()
            || !state.zappers_enabled(cx)
            || pending.as_ref().is_some_and(|(_, questions)| {
                questions
                    .iter()
                    .any(|q| q.id.starts_with("private-secret:"))
            })
        {
            self.zapper_prompt = Prompt::default();
            return pending;
        }
        let prompt = &mut self.zapper_prompt;
        if let Some((id, questions)) = pending {
            if prompt
                .wizard
                .as_ref()
                .is_none_or(|wizard| wizard.request_id != id)
            {
                prompt.reset_editor();
                prompt.decision = None;
                prompt.wizard = Some(Wizard::new(id, questions));
            }
        } else if !state.transcript.is_empty() || prompt.wizard.is_none() {
            let decision = state
                .zappers
                .iter()
                .find(|z| Some(&z.coordinator_chat_id) == state.selected_chat.as_ref())
                .and_then(|z| {
                    z.decisions
                        .iter()
                        .find(|d| d.answer.is_none() && !prompt.dismissed.contains(&d.id))
                        .map(|d| (z.id.clone(), d.clone()))
                });
            if prompt.wizard.take().is_some() || prompt.decision != decision {
                prompt.reset_editor();
                prompt.decision = decision;
            }
        }
        None
    }

    fn decision_event(&self, answer: Option<String>, cx: &mut Context<Self>) {
        if let Some((id, decision)) = &self.zapper_prompt.decision {
            cx.emit(ZapperDecisionAnswer {
                zapper_id: id.clone(),
                decision: decision.clone(),
                answer,
            });
        }
    }

    fn submit_zapper_answer(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &self.zapper_prompt.editor else {
            return;
        };
        let value = editor.read(cx).value(cx);
        if let Some(wizard) = self.zapper_prompt.wizard.as_mut() {
            if value.trim().is_empty() && !wizard.current().is_some_and(|q| q.multiline) {
                return;
            }
            wizard.set_typed(value);
            self.advance_zapper_question(cx);
        } else if !value.trim().is_empty() {
            self.decision_event(Some(value.trim().to_owned()), cx);
        }
    }

    pub(super) fn pick_zapper_option(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(wizard) = self.zapper_prompt.wizard.as_mut() else {
            return;
        };
        if wizard.current().is_none_or(|q| index >= q.options.len()) {
            return;
        }
        wizard.set_typed(String::new());
        let step = wizard.select(index);
        self.zapper_prompt.reset_editor();
        if matches!(step, WizardStep::AutoAdvance) {
            self.advance_zapper_question(cx);
        }
        cx.notify();
    }

    fn advance_zapper_question(&mut self, cx: &mut Context<Self>) {
        let Some(wizard) = self.zapper_prompt.wizard.as_mut() else {
            return;
        };
        let state = self.state.read(cx);
        if self.answered_requests.contains(&wizard.request_id)
            || state.selected_chat.as_ref() != Some(&self.current_key)
            || !state.zappers_enabled(cx)
            || state.engine().is_none()
            || pending_input_request(&state.transcript)
                .is_none_or(|(id, _)| id != wizard.request_id)
        {
            return;
        }
        match wizard.advance() {
            WizardStep::Done(answers) => {
                let request_id = wizard.request_id.clone();
                self.queue_input_answers(request_id, answers, cx);
            }
            _ => self.zapper_prompt.reset_editor(),
        }
        cx.notify();
    }

    fn zapper_answer_row(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = Theme::of(cx).clone();
        let wizard = self.zapper_prompt.wizard.as_ref();
        let multiline = wizard
            .and_then(Wizard::current)
            .is_some_and(|q| q.multiline);
        let focus_custom = self.zapper_prompt.custom && self.zapper_prompt.editor.is_none();
        let editor = self
            .zapper_prompt
            .editor
            .get_or_insert_with(|| {
                let editor = cx.new(|cx| {
                    if multiline {
                        TextInput::multiline("Write your answer…", window, cx)
                    } else {
                        TextInput::new("Write your answer…", window, cx)
                    }
                    .proportional()
                });
                if let Some(value) = wizard.and_then(|w| w.typed.get(w.page)) {
                    editor.update(cx, |input, cx| input.set_value(value.clone(), cx));
                }
                cx.subscribe(&editor, |this, input, _: &Submitted, cx| {
                    if this.zapper_prompt.editor.as_ref() == Some(&input) {
                        this.submit_zapper_answer(cx);
                    }
                })
                .detach();
                cx.subscribe(&editor, |_, _, _: &Changed, cx| cx.notify())
                    .detach();
                editor
            })
            .clone();
        if focus_custom {
            window.focus(&editor.focus_handle(cx), cx);
        }
        let disabled = !multiline && editor.read(cx).value(cx).trim().is_empty();
        let focused = editor.focus_handle(cx).is_focused(window);
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .rounded(px(11.))
                    .bg(theme.muted_fill())
                    .border_1()
                    .border_color(if focused {
                        theme.text_muted
                    } else {
                        gpui::transparent_black()
                    })
                    .px(px(10.))
                    .py(px(6.))
                    .when(multiline, |d| d.h(px(88.)))
                    .child(editor),
            )
            .child(
                send_button(&theme, "Send")
                    .id("zapper-answer-send")
                    .role(Role::Button)
                    .tab_index(0)
                    .when(disabled, |d| d.opacity(0.45))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !disabled {
                            this.submit_zapper_answer(cx)
                        }
                    })),
            )
            .into_any_element()
    }

    pub(super) fn render_zapper_prompt(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        if self.zapper_prompt.wizard.is_none() && self.zapper_prompt.decision.is_none() {
            return None;
        }
        let theme = Theme::of(cx).clone();
        let mut card = div()
            .flex()
            .flex_col()
            .gap(px(9.))
            .w_full()
            .rounded(px(20.))
            .border_1()
            .border_color(theme.border)
            .p(px(16.))
            .bg(theme.surface_card)
            .text_color(theme.text)
            .text_size(px(14.))
            .line_height(px(20.));
        let content = if let Some(wizard) = &self.zapper_prompt.wizard {
            if self.answered_requests.contains(&wizard.request_id) {
                return None;
            }
            let question = wizard.current()?;
            if question.approval_prompt.is_some() {
                self.render_permission_prompt(window, cx)
            } else {
                if wizard.questions.len() > 1 {
                    card = card.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(px(12.))
                            .text_color(theme.text_muted)
                            .child(wizard.counter())
                            .when(wizard.page > 0, |row| {
                                row.child(
                                    crate::popover::btn_ghost(
                                        &theme,
                                        "Back",
                                        "zapper-question-back",
                                    )
                                    .id("zapper-question-back")
                                    .role(Role::Button)
                                    .tab_index(0)
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            let prompt = &mut this.zapper_prompt;
                                            if let Some(wizard) = &mut prompt.wizard {
                                                if let Some(editor) = &prompt.editor {
                                                    wizard.set_typed(editor.read(cx).value(cx));
                                                }
                                                wizard.back();
                                            }
                                            prompt.reset_editor();
                                            cx.notify();
                                        },
                                    )),
                                )
                            }),
                    );
                }
                card = card.child(heading(&question.question));
                let custom = self.zapper_prompt.custom
                    || question.options.is_empty()
                    || question.multiline
                    || !wizard.typed[wizard.page].is_empty();
                let count = question.options.len();
                for (index, label) in question.options.iter().enumerate() {
                    card = card.child(
                        choice(&theme, index, label, wizard.is_picked(index), false)
                            .id(("zapper-option", index))
                            .role(Role::Button)
                            .tab_index(0)
                            .aria_label(label.clone())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.pick_zapper_option(index, cx)
                            })),
                    );
                }
                if custom {
                    card = card.child(self.zapper_answer_row(window, cx));
                } else {
                    card = card.child(
                        choice(&theme, count, "Something else", false, true)
                            .id("zapper-custom")
                            .role(Role::Button)
                            .tab_index(0)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.zapper_prompt.custom = true;
                                cx.notify();
                            })),
                    );
                    if question.multi_select && wizard.page_has_pick() {
                        card = card.child(
                            div().flex().justify_end().child(
                                send_button(&theme, "Continue")
                                    .id("zapper-question-continue")
                                    .role(Role::Button)
                                    .tab_index(0)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.advance_zapper_question(cx)
                                    })),
                            ),
                        );
                    }
                }
                card.into_any_element()
            }
        } else {
            let (_, decision) = self.zapper_prompt.decision.as_ref()?;
            let related = decision.worker_chat_id.is_some();
            card = card
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(px(12.))
                        .text_color(theme.text_muted)
                        .child("Needs your decision")
                        .child(
                            crate::popover::btn_ghost(&theme, "Dismiss", "zapper-dismiss")
                                .id("zapper-dismiss")
                                .role(Role::Button)
                                .tab_index(0)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some((_, decision)) = this.zapper_prompt.decision.take()
                                    {
                                        this.zapper_prompt.dismissed.insert(decision.id);
                                        this.zapper_prompt.reset_editor();
                                        this.on_state_changed(cx);
                                    }
                                })),
                        ),
                )
                .child(heading(&decision.question))
                .child(self.zapper_answer_row(window, cx));
            if related {
                card = card.child(
                    div().flex().child(
                        crate::popover::btn_ghost(
                            &theme,
                            "Open related thread ↗",
                            "zapper-related",
                        )
                        .id("zapper-related")
                        .role(Role::Button)
                        .tab_index(0)
                        .on_click(cx.listener(|this, _, _, cx| this.decision_event(None, cx))),
                    ),
                );
            }
            card.into_any_element()
        };
        Some(
            div()
                .id("zapper-inline-prompt")
                .w_full()
                .max_w(px(560.))
                .max_h(window.viewport_size().height * 0.4)
                .overflow_y_scroll()
                .child(content)
                .into_any_element(),
        )
    }
}

fn heading(text: &str) -> gpui::Div {
    div()
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .child(text.to_owned())
}

pub(super) fn send_button(theme: &Theme, label: &'static str) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .px(px(15.))
        .h(px(34.))
        .rounded_full()
        .bg(theme.text_strong)
        .text_color(theme.surface_card)
        .cursor_pointer()
        .hover(|d| d.opacity(0.88))
        .child(label)
}

fn choice(theme: &Theme, index: usize, label: &str, picked: bool, custom: bool) -> gpui::Div {
    let badge = if index < 26 {
        char::from(b'A' + index as u8).to_string()
    } else {
        (index + 1).to_string()
    };
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .py(px(4.))
        .rounded(px(8.))
        .cursor_pointer()
        .hover(|d| d.bg(crate::theme::ink(0.05)))
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .size(px(24.))
                .rounded(px(7.))
                .bg(if picked {
                    theme.text_strong
                } else {
                    theme.muted_fill()
                })
                .text_color(if picked {
                    theme.surface_card
                } else {
                    theme.text_muted
                })
                .text_size(px(12.))
                .child(badge),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .when(custom, |d| d.text_color(theme.text_muted))
                .child(label.to_owned()),
        )
}
