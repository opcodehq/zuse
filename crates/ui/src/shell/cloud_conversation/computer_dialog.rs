//! The computer menu's confirmations (restart, recreate, delete, and their
//! retries and resolutions) as a centered dialog over the app, not inside
//! the menu. Opening one closes the menu. Escape or a click outside
//! cancels; Enter confirms. An action with a request already on record
//! shows that request's state, and Check reads it again, here.
use super::computer::{Action, allowed, unavailable};
use super::*;

/// The dialog's question.
pub(super) fn title(action: Action) -> &'static str {
    match action {
        Action::Restart => "Restart the runtime?",
        Action::Recreate => "Recreate this computer?",
        Action::Delete => "Delete this computer?",
        Action::RetryRestart => "Retry the runtime restart?",
        Action::RetryRecreate => "Retry recreating this computer?",
        Action::RetryStart => "Ask for this computer again?",
        Action::Continue => "Continue with new commands?",
        Action::Discard => "Discard unstarted messages?",
    }
}

/// Whether the confirm button wears the app's destructive style.
pub(super) fn destructive(action: Action) -> bool {
    matches!(action, Action::Delete | Action::Discard)
}

/// Restart and recreation keep a request on record whose state Check reads.
fn checkable(action: Action) -> bool {
    matches!(
        action,
        Action::Restart | Action::Recreate | Action::RetryRestart | Action::RetryRecreate
    )
}

/// What a request's state reads as.
pub(super) fn request_state(state: &str) -> String {
    let mut words = state.replace('-', " ");
    if let Some(first) = words.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    words
}

impl CloudConversation {
    /// Review captures: `FIXTURE_DIALOG=restart|recreate|delete` opens that
    /// dialog when the computer menu opens.
    #[cfg(feature = "appshots-fixture")]
    pub(super) fn open_fixture_dialog(&mut self, cx: &mut Context<Self>) {
        let action = match std::env::var("FIXTURE_DIALOG").as_deref() {
            Ok("restart") => Action::Restart,
            Ok("recreate") => Action::Recreate,
            Ok("delete") => Action::Delete,
            _ => return,
        };
        self.ask_computer_action(action, cx);
    }

    /// Whether the confirm button can run now.
    fn dialog_ready(&self, action: Action) -> bool {
        self.operation.is_none()
            && self.availability.owner()
            && !self.earlier_request(action)
            && allowed(&self.computer.metadata, action)
    }

    /// Why the confirm button can't run, when nothing else in the dialog
    /// says so.
    fn dialog_blocked(&self, action: Action) -> Option<&'static str> {
        if self.operation.is_some() || self.dialog_ready(action) {
            None
        } else if self.earlier_request(action) {
            Some("An earlier request for this computer has no answer yet. Retry it from the menu.")
        } else {
            Some(unavailable(&self.computer.metadata))
        }
    }

    /// The confirm button or Enter: run the action, or read again whether it
    /// can run.
    fn confirm_computer_dialog(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.dialog_ready(action) {
            self.run_computer_dialog(cx);
        } else {
            self.refresh_computer(cx);
        }
    }

    /// Keys while a dialog shows: Escape cancels, Enter confirms; other
    /// plain keys stay out of the composer underneath. True when taken.
    pub(in crate::shell) fn computer_dialog_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(action) = self.computer.dialog else {
            return false;
        };
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        if modifiers.platform || modifiers.control {
            return false;
        }
        match keystroke.key.as_str() {
            "escape" => self.cancel_computer_action(cx),
            "enter" => self.confirm_computer_dialog(action, cx),
            _ => {}
        }
        true
    }

    /// The open dialog, centered over `viewport`.
    pub(in crate::shell) fn render_computer_dialog(
        &mut self,
        viewport: gpui::Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let action = self.computer.dialog?;
        let theme = Theme::of(cx).for_popup();
        let busy = self.operation.is_some();
        let checking = busy && self.computer.checking;
        let running = busy && !self.computer.checking;
        let ready = self.dialog_ready(action);
        let operation = &self.computer.metadata[action.summary()];
        let on_record = checkable(action) && operation["operationId"].is_string();
        let state = operation["state"].as_str().map(request_state);

        let mut card = popover::dialog_card(&theme)
            .id("computer-dialog")
            .w(px(400.))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.cancel_computer_action(cx)))
            .child(popover::dialog_title(&theme, title(action)))
            .child(
                div()
                    .mt(px(6.))
                    .child(popover::dialog_body(&theme, action.detail())),
            );
        if on_record {
            // The last request: its state, and Check to read it again.
            let mut status = div()
                .id("computer-dialog-check")
                .mt(px(12.))
                .h(px(28.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(6.))
                .bg(theme.muted_fill().opacity(0.4))
                .text_size(crate::typography::text_xs())
                .text_color(theme.text_muted)
                .child(div().flex_1().min_w_0().truncate().child(if checking {
                    "Checking…".to_owned()
                } else {
                    format!(
                        "Last request: {}",
                        state.clone().unwrap_or_else(|| "Unknown".into())
                    )
                }));
            if checking {
                status = status.child(crate::loaders::mini_mono_spinner(
                    "computer-dialog-check-spinner",
                    2.,
                    theme.text_muted,
                    cx.entity_id(),
                    cx,
                ));
            } else if !busy {
                status = status.child(
                    div()
                        .id("computer-dialog-check-again")
                        .px(px(6.))
                        .h(px(20.))
                        .flex()
                        .items_center()
                        .rounded(px(4.))
                        .cursor_pointer()
                        .hover(|el| el.bg(theme.element_hover).text_color(theme.text))
                        .child("Check")
                        .on_click(cx.listener(|this, _, _, cx| this.check_computer_dialog(cx))),
                );
            }
            card = card.child(status);
        }
        if let Some(error) = self.computer.error.clone() {
            card = card.child(
                div()
                    .mt(px(10.))
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.danger)
                    .child(SensitiveText::new(error)),
            );
        }
        if let Some(why) = self.dialog_blocked(action) {
            card = card.child(
                div()
                    .debug_selector(|| "computer-dialog-why".into())
                    .mt(px(10.))
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.text_muted)
                    .child(why),
            );
        }
        let label = if running {
            "Working…"
        } else {
            action.label()
        };
        let confirm = if destructive(action) {
            popover::btn_danger(&theme, label)
        } else {
            popover::btn_primary(&theme, label)
        };
        card = card.child(
            popover::dialog_footer(&theme)
                .child(
                    popover::btn_ghost(&theme, "Cancel", "computer-dialog-cancel")
                        .id("computer-dialog-cancel")
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_computer_action(cx))),
                )
                .child(
                    // Around the button, whose own hover sets its opacity.
                    div().opacity(if ready { 1. } else { 0.5 }).child(
                        confirm
                            .id("computer-dialog-confirm")
                            .debug_selector(|| "computer-dialog-confirm".into())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.confirm_computer_dialog(action, cx)
                            })),
                    ),
                ),
        );
        Some(popover::modal(
            "computer-dialog",
            viewport,
            card.into_any_element(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialogs_ask_a_short_question_and_style_destruction() {
        assert_eq!(title(Action::Recreate), "Recreate this computer?");
        assert_eq!(title(Action::Delete), "Delete this computer?");
        assert!(destructive(Action::Delete) && destructive(Action::Discard));
        assert!(!destructive(Action::Restart) && !destructive(Action::Recreate));
        assert!(checkable(Action::Recreate) && !checkable(Action::Delete));
        assert_eq!(request_state("attention-required"), "Attention required");
        assert_eq!(request_state("capturing"), "Capturing");
    }
}
