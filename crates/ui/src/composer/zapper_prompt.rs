use super::*;
use crate::question_card;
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
    // An unsolicited question must not turn an existing draft into an answer.
    use_composer: bool,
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
        if let Some((id, questions)) = pending {
            let prompt = &mut self.zapper_prompt;
            if prompt
                .wizard
                .as_ref()
                .is_none_or(|wizard| wizard.request_id != id)
            {
                prompt.reset_editor();
                prompt.decision = None;
                prompt.use_composer = self.input.read(cx).text().is_empty()
                    && !self.input.read(cx).dictation.phase.active()
                    && questions.iter().all(|q| {
                        q.approval_prompt.is_none()
                            && q.approval.is_none()
                            && q.prefill.as_deref().unwrap_or_default().is_empty()
                    });
                prompt.wizard = Some(Wizard::new(id, questions));
            }
        } else if !state.transcript.is_empty() || self.zapper_prompt.wizard.is_none() {
            let prompt = &mut self.zapper_prompt;
            prompt.use_composer = false;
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

    pub(super) fn zapper_answering(&self, cx: &App) -> bool {
        self.zapper_prompt.use_composer
            && self.editing_queued.is_none()
            && self.staged().is_empty()
            && self.staged_appshots().is_empty()
            && self.staged_note_count(cx) == 0
            && self.zapper_prompt.wizard.as_ref().is_some_and(|w| {
                !self.answered_requests.contains(&w.request_id) && w.current().is_some()
            })
    }

    pub(super) fn submit_zapper_reply(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.zapper_answering(cx) {
            return false;
        }
        let value = self.input.read(cx).text().to_owned();
        if !value.trim().is_empty() {
            self.zapper_prompt.wizard.as_mut().unwrap().set_typed(value);
            self.advance_zapper_question(cx);
        }
        true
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

    // RespondInput targets the existing request and needs no new model
    // selection. Both the inline choices and the composer check the same ID.
    pub(super) fn zapper_request_ready(&self, cx: &App) -> bool {
        let Some(wizard) = &self.zapper_prompt.wizard else {
            return false;
        };
        let state = self.state.read(cx);
        !self.answered_requests.contains(&wizard.request_id)
            && state.selected_chat.as_ref() == Some(&self.current_key)
            && state.zappers_enabled(cx)
            // An answer has a way to the computer that asked (see
            // `queue_input_answers`).
            && (self.cloud_command_target().is_some() || state.engine().is_some())
            && pending_input_request(&state.transcript)
                .is_some_and(|(id, _)| id == wizard.request_id)
    }

    fn advance_zapper_question(&mut self, cx: &mut Context<Self>) {
        if !self.zapper_request_ready(cx) {
            return;
        }
        let answering = self.zapper_answering(cx);
        let wizard = self.zapper_prompt.wizard.as_mut().unwrap();
        let step = wizard.advance();
        if answering {
            let next = if matches!(step, WizardStep::Done(_)) {
                String::new()
            } else {
                wizard.typed[wizard.page].clone()
            };
            self.input.update(cx, |input, cx| input.set_text(next, cx));
        }
        match step {
            WizardStep::Done(answers) => {
                let wizard = wizard.clone();
                self.answer_with_morph(&wizard, question_card::Source::Inline, answers, cx);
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
                    // The card is bubble-filled; the field stands out on it.
                    .bg(theme.surface_card)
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
        let look = question_card::Look::inline(&theme);
        let mut card = div()
            .flex()
            .flex_col()
            .gap(px(9.))
            .w_full()
            .rounded(px(look.radius_top))
            .border_1()
            .border_color(look.border)
            .p(px(12.))
            .bg(look.fill)
            .text_color(theme.text)
            .text_size(px(14.))
            .line_height(px(20.));
        let answering = self.zapper_answering(cx);
        let content = if let Some(wizard) = &self.zapper_prompt.wizard {
            if self.answered_requests.contains(&wizard.request_id) {
                return None;
            }
            let question = wizard.current()?;
            if question.approval_prompt.is_some() {
                // The approval is already a complete card with its own actions.
                return Some(self.render_permission_prompt(window, cx));
            } else {
                // Its rows' laid-out heights let an answer collapse them in
                // place (`crate::question_card`).
                let heights = self.inline_question_heights.clone();
                card = card.on_children_prepainted(move |bounds, _, _| {
                    *heights.borrow_mut() =
                        bounds.iter().map(|b| f32::from(b.size.height)).collect();
                });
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
                                            let answering = this.zapper_answering(cx);
                                            let prompt = &mut this.zapper_prompt;
                                            if let Some(wizard) = &mut prompt.wizard {
                                                if answering {
                                                    wizard.set_typed(
                                                        this.input.read(cx).text().to_owned(),
                                                    );
                                                } else if let Some(editor) = &prompt.editor {
                                                    wizard.set_typed(editor.read(cx).value(cx));
                                                }
                                                wizard.back();
                                                if answering {
                                                    let previous =
                                                        wizard.typed[wizard.page].clone();
                                                    this.input.update(cx, |input, cx| {
                                                        input.set_text(previous, cx)
                                                    });
                                                }
                                            }
                                            prompt.reset_editor();
                                            cx.notify();
                                        },
                                    )),
                                )
                            }),
                    );
                }
                card = card.child(question_card::prompt(
                    &question_card::Look::inline(&theme),
                    question.question.clone().into(),
                ));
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
                let show_continue = question.multi_select
                    && wizard.page_has_pick()
                    && if answering {
                        self.input.read(cx).text().is_empty()
                    } else {
                        !custom
                    };
                if !answering && custom {
                    card = card.child(self.zapper_answer_row(window, cx));
                } else if !answering {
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
                }
                if show_continue {
                    card = card.child(
                        div().flex().justify_end().child(
                            send_button(&theme, "Continue")
                                .id("zapper-question-continue")
                                .role(Role::Button)
                                .tab_index(0)
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.advance_zapper_question(cx)),
                                ),
                        ),
                    );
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
        // Where the card is drawn: an answer's move starts there.
        let open_card = self.open_card_bounds.clone();
        Some(
            div()
                .on_children_prepainted(move |bounds, _, _| open_card.set(bounds.first().copied()))
                .id("zapper-inline-prompt")
                .w_full()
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

pub(super) fn send_button(theme: &Theme, label: impl Into<SharedString>) -> gpui::Div {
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
        .child(label.into())
}

/// An option row on the inline card, from the same pieces the answered card
/// draws with, so an answer can move it in place.
fn choice(theme: &Theme, index: usize, label: &str, picked: bool, custom: bool) -> gpui::Div {
    let look = question_card::Look::inline(theme);
    question_card::option_row(
        &look,
        question_card::badge(
            if picked {
                question_card::Badge::Picked(index)
            } else {
                question_card::Badge::Key(index)
            },
            &look,
        ),
        label.to_owned().into(),
        if custom {
            theme.text_muted
        } else {
            look.label_color
        },
    )
    .cursor_pointer()
    .hover(|d| d.bg(crate::theme::ink(0.05)))
}

/// The question card as the desktop release gate (`crate::shell::release_gate`)
/// reads and answers it: what the user sees above the composer, and the
/// answer a person gives.
#[cfg(all(test, feature = "release-gate"))]
impl Composer {
    /// The question the card shows and its option labels, while unanswered.
    pub(crate) fn gate_question(&self) -> Option<(String, Vec<String>)> {
        let wizard = self
            .zapper_prompt
            .wizard
            .as_ref()
            .or(self.wizard.as_ref())?;
        if self.answered_requests.contains(&wizard.request_id) {
            return None;
        }
        let question = wizard.current()?;
        Some((question.question.clone(), question.options.clone()))
    }

    /// Which card and page is in front, while unanswered: `(request, page)`.
    /// Pages can repeat a question's text; this tells them apart.
    pub(crate) fn gate_question_page(&self) -> Option<(String, usize)> {
        let wizard = self
            .zapper_prompt
            .wizard
            .as_ref()
            .or(self.wizard.as_ref())?;
        if self.answered_requests.contains(&wizard.request_id) {
            return None;
        }
        Some((wizard.request_id.clone(), wizard.page))
    }

    /// Answer the card as a person does: type `answer` and press Send when
    /// the composer takes the answer, else pick the first option. Says how.
    pub(crate) fn gate_answer_question(
        &mut self,
        answer: &str,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        if self.zapper_answering(cx) || self.wizard.is_some() {
            self.input
                .update(cx, |input, cx| input.set_text(answer.to_owned(), cx));
            self.submit_with(SubmitIntent::Enter, cx);
            return Ok(format!("typed {answer:?} and pressed Send"));
        }
        let Some(option) = self
            .zapper_prompt
            .wizard
            .as_ref()
            .and_then(|wizard| wizard.current())
            .and_then(|question| question.options.first().cloned())
        else {
            return Err("no question card to answer".into());
        };
        self.pick_zapper_option(0, cx);
        Ok(format!("picked the first option {option:?}"))
    }
}
