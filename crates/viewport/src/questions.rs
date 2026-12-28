//! Approval and question controls use the engine's durable respond-input command.
use super::*;
use crate::assets::icon;
use crate::composer_style as composer;
use crate::localization::message as tr;
use crate::palette;
use crate::shell::{column, label};
use zuse_i18n::messages as msg;
use zuse_protocol::UserInputQuestion;

impl WorkspaceView {
    pub(super) fn reset_inputs(&mut self, cx: &mut Context<Self>) {
        self.secret_text
            .update(cx, |input, cx| input.set_value(String::new(), cx));
        self.secret_editing = None;
        self.input_answers.clear();
        self.input_pending.clear();
        self.input_submitted.clear();
        self.input_editing = None;
        self.expanded_parts.clear();
        self.input_text
            .update(cx, |input, cx| input.set_value(String::new(), cx));
    }
    pub(super) fn clear_closed_secret(&mut self, cx: &mut Context<Self>) {
        let pending = self.pending_composer_question().is_some_and(|(id, qs)| {
            self.secret_editing.as_deref() == Some(id.as_str())
                && qs[0].id.starts_with("private-secret:")
        });
        if self.secret_editing.is_some() && !pending {
            self.secret_text
                .update(cx, |input, cx| input.set_value(String::new(), cx));
            self.secret_editing = None;
        }
        if let Some((request, questions)) = self.pending_composer_question() {
            if !questions[0].id.starts_with("private-secret:")
                && self
                    .input_editing
                    .as_ref()
                    .is_none_or(|(r, _)| r != &request)
            {
                self.input_text.update(cx, |i, cx| {
                    i.set_value(questions[0].prefill.clone().unwrap_or_default(), cx)
                });
                self.input_editing = Some((request.clone(), questions[0].id.clone()));
            }
            if questions[0].id.starts_with("private-secret:")
                && self.secret_editing.as_deref() != Some(request.as_str())
                && !self.input_submitted.contains(&request)
            {
                self.secret_text
                    .update(cx, |i, cx| i.set_value(String::new(), cx));
                self.secret_editing = Some(request);
            }
        }
    }
    pub(super) fn pending_composer_question(&self) -> Option<(String, Vec<UserInputQuestion>)> {
        self.messages
            .iter()
            .rev()
            .find(|m| m.role == zuse_model::MessageRole::Assistant)
            .and_then(|m| {
                m.parts.iter().find_map(|p| match p {
                    zuse_model::MessagePart::Input {
                        request_id,
                        questions,
                        resolved: false,
                        ..
                    } if !questions.is_empty() => Some((request_id.clone(), questions.clone())),
                    _ => None,
                })
            })
    }
    pub(super) fn send_question_answer(&mut self, cx: &mut Context<Self>) {
        let Some((request, questions)) = self.pending_composer_question() else {
            return;
        };
        if self.transcript_blocked() || self.input_submitted.contains(&request) {
            return;
        }
        if let Some(id) = questions[0].id.strip_prefix("private-secret:") {
            self.submit_secret_composer(&request, id, false, cx);
            return;
        }
        let index = self
            .input_editing
            .as_ref()
            .filter(|(r, _)| r == &request)
            .and_then(|(_, id)| questions.iter().position(|q| &q.id == id))
            .unwrap_or(0);
        self.stash_question_text(&request, &questions[index], cx);
        let answered = self
            .input_answers
            .get(&request)
            .is_some_and(|a| !a.selected(&questions[index].id).is_empty());
        if !answered {
            return;
        }
        if index + 1 < questions.len() {
            let next = &questions[index + 1];
            let text = self
                .input_answers
                .get(&request)
                .map(|a| {
                    a.selected(&next.id)
                        .iter()
                        .filter(|v| !next.options.contains(v))
                        .cloned()
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .filter(|s| !s.is_empty())
                .or_else(|| next.prefill.clone())
                .unwrap_or_default();
            self.input_editing = Some((request, next.id.clone()));
            self.input_text
                .update(cx, |input, cx| input.set_value(text, cx));
        } else {
            self.submit_input(request, questions, cx);
        }
        cx.notify();
    }
    fn stash_question_text(
        &mut self,
        request: &str,
        q: &UserInputQuestion,
        cx: &mut Context<Self>,
    ) {
        let text = self.input_text.read(cx).value(cx);
        let answers = self.input_answers.entry(request.into()).or_default();
        if !text.trim().is_empty()
            || answers
                .selected(&q.id)
                .iter()
                .any(|v| !q.options.contains(v))
        {
            answers.set_text(q, &text);
        }
    }
    fn submit_secret_composer(
        &mut self,
        request: &str,
        id: &str,
        decline: bool,
        cx: &mut Context<Self>,
    ) {
        if self.transcript_blocked() || self.input_submitted.contains(request) {
            return;
        }
        let Some(chat) = &self.selected else {
            return;
        };
        let value = if decline {
            String::new()
        } else {
            self.secret_text.read(cx).value(cx)
        };
        if !decline && value.is_empty() {
            return;
        }
        let params = json!({"chatId":chat["id"],"targetDeviceId":chat["deviceId"],"requestId":request,"secretId":id,"decline":decline,"value":value});
        let call = self.call(methods::SUBMIT_PRIVATE_SECRET, params);
        self.secret_text
            .update(cx, |i, cx| i.set_value(String::new(), cx));
        self.secret_editing = None;
        self.input_pending.insert(call, request.into());
        self.input_submitted.insert(request.into());
        cx.notify();
    }
    pub(super) fn question_composer(
        &self,
        request: &str,
        questions: &[UserInputQuestion],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::shell::row;
        let index = self
            .input_editing
            .as_ref()
            .filter(|(r, _)| r == request)
            .and_then(|(_, id)| questions.iter().position(|q| &q.id == id))
            .unwrap_or(0);
        let q = &questions[index];
        let secret = q.id.starts_with("private-secret:");
        let busy = self.input_submitted.contains(request);
        let accent: Hsla = palette::rgb(0x89ca21).into();
        let text: Hsla = palette::rgb(crate::shell::TEXT).into();
        let muted: Hsla = palette::rgb(crate::shell::MUTED).into();
        let wash = |alpha: f32| -> Hsla {
            if palette::is_light() {
                gpui::hsla(0., 0., 0., alpha * 0.8)
            } else {
                gpui::hsla(0., 0., 1., alpha)
            }
        };
        let eyebrow = if secret {
            "Private value requested".to_string()
        } else if q.multi_select {
            tr(cx, msg::chat::question_card_multiple_choice_hint).to_string()
        } else {
            "Question".to_string()
        };
        // Header: a quiet eyebrow with step dots, then the question itself.
        let mut card = column().gap_3().child(
            column()
                .gap_1()
                .child(
                    row()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(11.))
                                .line_height(px(14.))
                                .text_color(muted)
                                .child(eyebrow),
                        )
                        .when(questions.len() > 1, |d| {
                            d.child(row().gap(px(4.)).children((0..questions.len()).map(|i| {
                                div()
                                    .h(px(4.))
                                    .w(px(if i == index { 14. } else { 4. }))
                                    .rounded_full()
                                    .bg(if i <= index { accent } else { wash(0.14) })
                            })))
                            .child(
                                div().text_size(px(11.)).text_color(muted).child(format!(
                                    "{}/{}",
                                    index + 1,
                                    questions.len()
                                )),
                            )
                        }),
                )
                .child(
                    div()
                        .id("question-composer-prompt")
                        .max_h(px(220.))
                        .overflow_y_scroll()
                        .text_size(px(14.))
                        .line_height(px(21.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(text)
                        .child(q.question.clone()),
                ),
        );
        // Options: plain rows on the tray; the pick gets an accent tint and check.
        if !q.options.is_empty() {
            let mut options = column().gap(px(2.));
            for (i, option) in q.options.iter().enumerate() {
                let request = request.to_owned();
                let question = q.clone();
                let option = option.clone();
                let picked = self
                    .input_answers
                    .get(&request)
                    .is_some_and(|a| a.selected(&q.id).contains(&option));
                let hover = if picked {
                    accent.opacity(0.2)
                } else {
                    wash(0.05)
                };
                options = options.child(
                    row()
                        .id(SharedString::from(format!("question-pick-{i}")))
                        .role(if q.multi_select {
                            Role::CheckBox
                        } else {
                            Role::RadioButton
                        })
                        .aria_label(SharedString::from(option.clone()))
                        .aria_selected(picked)
                        .gap(px(10.))
                        .min_h(px(38.))
                        .px(px(10.))
                        .py(px(8.))
                        .rounded(px(10.))
                        .when(picked, |d| d.bg(accent.opacity(0.14)))
                        .when(!busy, |d| d.cursor_pointer().hover(move |s| s.bg(hover)))
                        .when(busy && !picked, |d| d.opacity(0.5))
                        .child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .size(px(20.))
                                .rounded(px(6.))
                                .when(picked, |d| d.bg(accent))
                                .text_size(px(11.))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(palette::rgb(crate::shell::FAINT))
                                .map(|d| {
                                    if picked {
                                        d.child(
                                            icon("check")
                                                .size(px(13.))
                                                .text_color(palette::on_solid(accent)),
                                        )
                                    } else {
                                        d.child((i + 1).to_string())
                                    }
                                }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(13.))
                                .line_height(px(19.))
                                .text_color(if picked { text } else { text.opacity(0.78) })
                                .when(picked, |d| d.font_weight(gpui::FontWeight::MEDIUM))
                                .child(option.clone()),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !busy {
                                this.input_answers
                                    .entry(request.clone())
                                    .or_default()
                                    .choose(&question, &option);
                                cx.notify();
                            }
                        })),
                );
            }
            card = card.child(options);
        }
        let ghost = |id: &'static str, name: SharedString| {
            row()
                .id(id)
                .role(Role::Button)
                .aria_label(name.clone())
                .cursor_pointer()
                .h(px(28.))
                .px(px(10.))
                .rounded(px(8.))
                .text_size(px(12.))
                .text_color(muted)
                .hover(move |s| s.bg(wash(0.07)).text_color(text))
                .child(name)
        };
        let mut footer = row().gap_1().child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(11.))
                .pl(px(4.))
                .text_color(palette::rgb(crate::shell::FAINT))
                .child(if secret {
                    "Used once · kept out of chat"
                } else if q.options.is_empty() {
                    "Type your answer"
                } else {
                    "Pick an option or type your own"
                }),
        );
        if secret {
            let request = request.to_owned();
            let id = q.id.strip_prefix("private-secret:").unwrap().to_owned();
            footer = footer.child(
                ghost(
                    "decline-composer-secret",
                    tr(cx, msg::projects::masters_decline).into(),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.submit_secret_composer(&request, &id, true, cx)
                })),
            );
        }
        if index > 0 {
            let request = request.to_owned();
            let id = questions[index - 1].id.clone();
            footer = footer.child(
                ghost(
                    "question-composer-back",
                    tr(cx, msg::chat::checkpoints_back).into(),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some((_, qs)) = this.pending_composer_question() {
                        let active = this
                            .input_editing
                            .as_ref()
                            .and_then(|(_, qid)| qs.iter().find(|q| &q.id == qid))
                            .unwrap_or(&qs[0])
                            .clone();
                        this.stash_question_text(&request, &active, cx);
                    }
                    this.input_editing = Some((request.clone(), id.clone()));
                    let question = this
                        .pending_composer_question()
                        .and_then(|(_, qs)| qs.into_iter().find(|q| q.id == id));
                    let text = question
                        .as_ref()
                        .map(|q| {
                            this.input_answers
                                .get(&request)
                                .map(|a| {
                                    a.selected(&id)
                                        .iter()
                                        .filter(|v| !q.options.contains(v))
                                        .cloned()
                                        .collect::<Vec<_>>()
                                        .join("\n")
                                })
                                .unwrap_or_default()
                        })
                        .unwrap_or_default();
                    this.input_text.update(cx, |i, cx| i.set_value(text, cx));
                    cx.notify();
                })),
            );
        }
        let send_label = if busy {
            "Sending…".to_string()
        } else if secret {
            "Approve and use".to_string()
        } else if index + 1 == questions.len() {
            crate::localization::text("chat-question_card_submit_answer", cx)
        } else {
            crate::localization::text("chat-question_card_continue", cx)
        };
        let send_hover = accent.opacity(0.88);
        footer = footer.child(
            row()
                .id("question-composer-send")
                .role(Role::Button)
                .aria_label(SharedString::from(send_label.clone()))
                .h(px(28.))
                .px(px(14.))
                .rounded(px(8.))
                .bg(accent)
                .text_size(px(12.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(palette::on_solid(accent))
                .when(busy, |d| d.opacity(0.6))
                .when(!busy, |d| {
                    d.cursor_pointer().hover(move |s| s.bg(send_hover))
                })
                .child(send_label)
                .on_click(cx.listener(|this, _, _, cx| this.send_question_answer(cx))),
        );
        // The question and its options ride in a tray docked on the composer,
        // and the composer itself takes a typed answer.
        column()
            .w_full()
            .max_w(px(composer::CONVERSATION_WIDTH + 24.))
            .min_w_0()
            .self_center()
            .flex_shrink_0()
            .px(px(12.))
            .pb(px(12.))
            .pt_2()
            .child(
                card.w(gpui::relative(14. / 15.))
                    .self_center()
                    .px(px(12.))
                    .pt(px(12.))
                    .pb(px(10.))
                    .rounded_t(px(composer::RADIUS))
                    .bg(palette::composer_toolbar()),
            )
            .child(
                column()
                    .w_full()
                    .min_w_0()
                    .rounded(px(composer::RADIUS))
                    .border_1()
                    .border_color(palette::composer_border())
                    .bg(palette::composer_background())
                    .shadow_sm()
                    .child(
                        div()
                            .w_full()
                            .px_3()
                            .pt(px(composer::EDITOR_PAD_TOP))
                            .pb(px(composer::EDITOR_PAD_BOTTOM))
                            .min_h(px(composer::EDITOR_MIN
                                + composer::EDITOR_PAD_TOP
                                + composer::EDITOR_PAD_BOTTOM))
                            .child(if secret {
                                self.secret_text.clone()
                            } else {
                                self.input_text.clone()
                            }),
                    )
                    .child(footer.px(px(10.)).pt(px(4.)).pb_2()),
            )
            .into_any_element()
    }
    pub(super) fn receive_input(&mut self, id: u64, frame: &Value) {
        if frame.get("ok").is_some() || frame.get("err").is_some() || frame["done"] == true {
            if let Some(request) = self.input_pending.remove(&id) {
                if frame.get("err").is_some() {
                    self.input_submitted.remove(&request);
                }
            }
        }
    }
    fn submit_input(
        &mut self,
        request: String,
        questions: Vec<UserInputQuestion>,
        cx: &mut Context<Self>,
    ) {
        if self.transcript_blocked() {
            return;
        }
        if self.input_submitted.contains(&request) {
            return;
        }
        let Some(chat) = &self.selected else {
            return;
        };
        let Some(answers) = self
            .input_answers
            .get(&request)
            .and_then(|answers| answers.complete(&questions))
        else {
            return;
        };
        let id=self.call(methods::QUEUE_COMMAND,json!({"chatId":chat["id"],"targetDeviceId":chat["deviceId"],"command":{"kind":"respondInput","requestId":request,"answers":answers}}));
        self.input_pending.insert(id, request.clone());
        self.input_submitted.insert(request);
        cx.notify();
    }
    pub(super) fn input_card(&self, part: &Value, _cx: &mut Context<Self>) -> AnyElement {
        let questions = serde_json::from_value::<Vec<UserInputQuestion>>(part["questions"].clone())
            .unwrap_or_default();
        let answers =
            serde_json::from_value::<Vec<zuse_protocol::UserInputAnswer>>(part["answers"].clone())
                .unwrap_or_default();
        let muted: Hsla = palette::rgb(crate::shell::MUTED).into();
        column()
            .gap_2()
            .p_3()
            .child(label(if part["resolved"] == true {
                "Answered"
            } else {
                "Question"
            }))
            .children(questions.iter().map(|q| {
                let answer = answers
                    .iter()
                    .find(|a| a.question_id == q.id)
                    .map(|a| {
                        let files = a
                            .attachments
                            .iter()
                            .filter_map(|file| file.rsplit(['/', '\\']).next());
                        let said = a.labels.iter().map(String::as_str);
                        said.chain(files).collect::<Vec<_>>().join(", ")
                    })
                    .filter(|a| !a.trim().is_empty());
                column()
                    .gap_1()
                    .child(div().text_size(px(13.)).child(q.question.clone()))
                    .children(answer.map(|a| div().text_size(px(13.)).text_color(muted).child(a)))
            }))
            .into_any_element()
    }
}
