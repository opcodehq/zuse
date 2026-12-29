//! Shown under a key field that holds 1Password references: what Zuse does
//! with them, and a check on the computer that will read them.
use crate::{localization::message as tr, onboarding::look};
use gpui::{prelude::*, *};
use std::rc::Rc;
use zuse_i18n::messages as msg;
use zuse_protocol::secret_reference::{
    SecretProblem, SecretReferenceCheck, is_reference, split_scheme,
};

/// Asks the computer that runs the agent. The error is for a computer that
/// can't be asked.
pub type Ask = Rc<dyn Fn(String, &mut App) -> Task<Result<SecretReferenceCheck, SharedString>>>;

enum State {
    Unchecked,
    Checking { _asking: Task<()> },
    Found,
    Problem(SharedString),
}

pub struct ReferenceCheck {
    ask: Ask,
    /// The colour of quiet text around the field.
    muted: fn(&App) -> Hsla,
    references: Vec<String>,
    state: State,
}

impl ReferenceCheck {
    pub fn new(ask: Ask, muted: fn(&App) -> Hsla) -> Self {
        Self {
            ask,
            muted,
            references: Vec::new(),
            state: State::Unchecked,
        }
    }

    /// The values now in the field. Nothing is shown when none is a reference.
    pub fn set_values<'a>(
        &mut self,
        values: impl IntoIterator<Item = &'a str>,
        cx: &mut Context<Self>,
    ) {
        let references: Vec<String> = values
            .into_iter()
            .map(|value| split_scheme(value).1.trim())
            .filter(|value| is_reference(value))
            .map(str::to_owned)
            .collect();
        if references != self.references {
            self.references = references;
            self.state = State::Unchecked;
            cx.notify();
        }
    }

    /// Whether the field holds a reference, so there is something to show.
    pub fn is_shown(&self) -> bool {
        !self.references.is_empty()
    }

    pub fn check(&mut self, cx: &mut Context<Self>) {
        let (ask, references) = (self.ask.clone(), self.references.clone());
        let asking = cx.spawn(async move |this, cx| {
            let mut state = State::Found;
            for reference in &references {
                let Ok(asked) = this.update(cx, |_, cx| ask(reference.clone(), cx)) else {
                    return;
                };
                let problem = match asked.await {
                    Ok(SecretReferenceCheck { problem: None, .. }) => continue,
                    Ok(SecretReferenceCheck { problem, message }) => {
                        let known = problem.filter(|problem| *problem != SecretProblem::Failed);
                        // A newer engine explains what this app has no words for.
                        match (known, message) {
                            (None, Some(message)) => message.into(),
                            (known, _) => cx.update(|cx| {
                                problem_text(known.unwrap_or(SecretProblem::Failed), cx)
                            }),
                        }
                    }
                    Err(error) => error,
                };
                state = State::Problem(if references.len() > 1 {
                    format!("{reference}: {problem}").into()
                } else {
                    problem
                });
                break;
            }
            this.update(cx, |this, cx| {
                this.state = state;
                cx.notify();
            })
            .ok();
        });
        self.state = State::Checking { _asking: asking };
        cx.notify();
    }
}

fn problem_text(problem: SecretProblem, cx: &App) -> SharedString {
    match problem {
        SecretProblem::Malformed => tr(cx, msg::secrets::problem_malformed),
        SecretProblem::NotInstalled => tr(cx, msg::secrets::problem_not_installed),
        SecretProblem::Locked => tr(cx, msg::secrets::problem_locked),
        SecretProblem::SignedOut => tr(cx, msg::secrets::problem_signed_out),
        SecretProblem::SeveralAccounts => tr(cx, msg::secrets::problem_several_accounts),
        SecretProblem::NoAccess => tr(cx, msg::secrets::problem_no_access),
        SecretProblem::NotFound => tr(cx, msg::secrets::problem_not_found),
        SecretProblem::Empty => tr(cx, msg::secrets::problem_empty),
        SecretProblem::TimedOut => tr(cx, msg::secrets::problem_timed_out),
        SecretProblem::Failed => tr(cx, msg::secrets::problem_failed),
    }
    .into()
}

impl Render for ReferenceCheck {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.is_shown() {
            return Empty.into_any_element();
        }
        let checking = matches!(self.state, State::Checking { .. });
        let muted = (self.muted)(cx);
        let line = match &self.state {
            State::Unchecked => look::note(tr(cx, msg::secrets::reference_idle)).text_color(muted),
            State::Checking { .. } => {
                look::note(tr(cx, msg::secrets::reference_checking)).text_color(muted)
            }
            State::Found => {
                look::connected(tr(cx, msg::secrets::reference_found)).text_color(muted)
            }
            State::Problem(problem) => look::error(problem.clone()),
        };
        div()
            .debug_selector(|| "secret-reference".into())
            .w_full()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                line.id("secret-reference-state")
                    .role(Role::Status)
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.))
                    .line_height(px(17.)),
            )
            .when(!matches!(self.state, State::Found), |row| {
                row.child(
                    look::link(
                        "secret-reference-check",
                        tr(cx, msg::secrets::reference_check),
                    )
                    .debug_selector(|| "secret-reference-check".into())
                    .flex_none()
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(look::text())
                    .when(checking, |button| button.opacity(0.5).cursor_default())
                    .when(!checking, |button| {
                        button
                            .on_click(cx.listener(|this, _, _, cx| this.check(cx)))
                            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                    this.check(cx);
                                    cx.stop_propagation();
                                }
                            }))
                    }),
                )
            })
            .into_any_element()
    }
}
