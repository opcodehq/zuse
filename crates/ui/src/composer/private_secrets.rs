//! Secret entry never borrows the composer, its drafts, or durable question answers.
use super::*;
use zuse_protocol::secret_reference::{SecretProblem, is_reference};
use zuse_viewport::{input::TextInput, secret_reference::ReferenceCheck};

/// The secret field of the request `request`.
pub(super) struct PrivateInput {
    pub request: String,
    pub input: Entity<TextInput>,
    /// Shown when the field names a 1Password item instead of a value.
    pub references: Entity<ReferenceCheck>,
}

impl Composer {
    pub(super) fn private_question(&self) -> bool {
        self.wizard
            .as_ref()
            .and_then(|w| w.current())
            .is_some_and(|q| q.id.starts_with("private-secret:"))
    }
    pub(super) fn clear_private_input(&mut self, cx: &mut Context<Self>) {
        if let Some(private) = self.private_input.take() {
            private
                .input
                .update(cx, |input, cx| input.set_value(String::new(), cx));
        }
    }
    pub(super) fn prepare_private_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = self.wizard.as_ref().map(|w| w.request_id.clone()) else {
            return;
        };
        if self
            .private_input
            .as_ref()
            .is_none_or(|private| private.request != request)
        {
            self.clear_private_input(cx);
            let input = cx.new(|cx| {
                TextInput::password("Enter a secret or a 1Password reference…", window, cx)
            });
            let composer = cx.weak_entity();
            let references = cx.new(|_| {
                crate::secret_checks::field_check(std::rc::Rc::new(move |reference, cx| {
                    let asked = composer.read_with(cx, |composer, cx| {
                        let state = composer.state.clone();
                        let host = state.read(cx).selected_chat_row();
                        (state.clone(), host.map(|chat| chat.device_id.clone()))
                    });
                    match asked {
                        Ok((state, host)) => crate::secret_checks::ask(&state, host, reference, cx),
                        Err(_) => Task::ready(Ok(Err(SecretProblem::Failed).into())),
                    }
                }))
            });
            cx.subscribe_in(
                &input,
                window,
                |this, _, _: &zuse_viewport::input::Submitted, _, cx| {
                    this.submit_private_secret(false, cx)
                },
            )
            .detach();
            cx.subscribe(&input, |_, _, _: &zuse_viewport::input::Changed, cx| {
                cx.notify()
            })
            .detach();
            self.private_input = Some(PrivateInput {
                request,
                input,
                references,
            });
        }
    }
    pub(super) fn submit_private_secret(&mut self, decline: bool, cx: &mut Context<Self>) {
        let Some(wizard) = self.wizard.clone() else {
            return;
        };
        let Some(question) = wizard.current() else {
            return;
        };
        let Some(id) = question.id.strip_prefix("private-secret:") else {
            return;
        };
        let value = self
            .private_input
            .as_ref()
            .filter(|private| private.request == wizard.request_id)
            .map(|private| private.input.read(cx).value(cx))
            .unwrap_or_default();
        if !decline && value.is_empty() {
            return;
        }
        let state = self.state.read(cx);
        let Some(engine) = state.engine().cloned() else {
            return;
        };
        let Some(chat) = state.selected_chat_row() else {
            return;
        };
        let chat_id = chat.id.clone();
        let params = serde_json::json!({"chatId":chat_id,"targetDeviceId":chat.device_id,"requestId":wizard.request_id,"secretId":id,"decline":decline,"value":if decline { "" } else { value.as_str() }});
        let refusal = crate::secret_checks::refusal(state, Some(&chat.device_id), &params, cx);
        if let Some(refusal) = refusal {
            self.failure = Some(refusal.into());
            self.failure_key = Some(chat_id);
            cx.notify();
            return;
        }
        // A reference isn't a secret: it stays, so it can be corrected.
        let reference = !decline && is_reference(&value);
        if !reference {
            self.clear_private_input(cx);
        }
        self.answered_requests.insert(wizard.request_id.clone());
        self.wizard = None;
        let draft = self.drafts.text(&self.current_key).to_owned();
        self.input.update(cx, |input, cx| {
            input.set_text(draft, cx);
            input.set_placeholder("Do anything…", cx);
            input.set_key_context(MESSAGE_COMPOSER_CONTEXT, cx);
        });
        self.answers_in_flight
            .insert(wizard.request_id.clone(), chat_id.clone());
        cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call_scoped(methods::SUBMIT_PRIVATE_SECRET, params)
                .await;
            this.update(cx, |this, _| {
                this.answers_in_flight.remove(&wizard.request_id);
            })
            .ok();
            if let Err(error) = result {
                this.update(cx, |this, cx| {
                    this.failure = Some(if reference {
                        error.to_string().into()
                    } else {
                        "Private secret submission failed or expired. Re-enter the secret to retry."
                            .into()
                    });
                    this.failure_key = Some(chat_id.clone());
                    this.answered_requests.remove(&wizard.request_id);
                    if this.state.read(cx).selected_chat.as_deref() == Some(chat_id.as_str()) {
                        this.wizard = Some(wizard);
                    }
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
        cx.notify();
    }
}

#[cfg(feature = "appshots-fixture")]
impl Composer {
    pub fn fixture_question_answer(&mut self, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            input.set_text(
                "Generate release notes from merged pull requests, grouped by feature.",
                cx,
            )
        });
    }

    /// Finish the first question, then pick an option on the second.
    pub fn fixture_question_pick(&mut self, cx: &mut Context<Self>) {
        self.wizard_advance(cx);
        self.wizard_select(0, cx);
    }

    /// Populate the real password editor with a synthetic value for visual QA.
    pub fn fixture_private_secret(&mut self, value: &str, cx: &mut Context<Self>) {
        if let Some(private) = &self.private_input {
            private
                .input
                .update(cx, |input, cx| input.set_value(value.into(), cx));
        }
    }
}
