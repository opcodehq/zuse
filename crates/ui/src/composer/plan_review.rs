//! The plan review that replaces the composer after a plan-mode turn.
//!
//! A plan-mode turn ends with a plan and no changes. Approve turns plan mode
//! off and asks the agent to implement it in the same conversation; Keep
//! planning leaves plan mode on and hands the composer back for feedback.
//! The plan itself is read off the transcript
//! ([`zuse_model::plan_awaiting_review`]), so it works for every agent and
//! for local and cloud chats alike.
use super::*;
use crate::{icons, popover};
use gpui::AnyElement;

/// How long Approve waits for the plan-mode change to be saved before it
/// gives up on sending the implement message.
const APPROVE_SEND_WAIT: Duration = Duration::from_secs(20);

#[derive(Default)]
pub(super) struct PlanReview {
    /// Per chat, the plan entry the user chose to keep refining (or already
    /// approved), so the review does not reappear for that turn.
    settled: HashMap<String, String>,
    /// Approve's implement message for one chat, waiting for plan mode to
    /// be saved off.
    sending: Option<(String, Task<()>)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ApproveOutcome {
    Sent,
    /// Plan mode was turned back on before the message went out.
    Withdrawn,
    /// The chat never became ready to send, or the send was refused.
    Unsent,
}

enum ApproveStep {
    Done(ApproveOutcome),
    Wait,
    Away,
}

const APPROVE_POLL: Duration = Duration::from_millis(50);

impl Composer {
    /// The chat and plan entry waiting for review: the selected chat is in
    /// plan mode, idle, has nothing queued, and its last turn reads as a plan.
    pub(super) fn plan_review(&self, cx: &App) -> Option<(String, String)> {
        if self.wizard.is_some()
            || self.sending
            || self.editing_queued.is_some()
            || !self.plan_mode(cx)
        {
            return None;
        }
        let state = self.state.read(cx);
        let chat = state.selected_chat.clone()?;
        if self
            .plan_review
            .sending
            .as_ref()
            .is_some_and(|(sending, _)| *sending == chat)
            || !state.queue.is_empty()
            || matches!(
                state.indicator_for(&chat, crate::state::clock_now()),
                Indicator::Working | Indicator::AwaitingInput
            )
        {
            return None;
        }
        let entry = zuse_model::plan_awaiting_review(&state.transcript)?;
        (self.plan_review.settled.get(&chat) != Some(&entry.id)).then(|| (chat, entry.id.clone()))
    }

    /// Approve: plan mode off, then the implement message once that change is
    /// saved (a send while it is still saving could carry plan mode).
    pub(super) fn approve_plan(&mut self, cx: &mut Context<Self>) {
        let Some((chat, entry)) = self.plan_review(cx) else {
            return;
        };
        self.toggle_plan_mode(cx);
        if self.plan_mode(cx) {
            // The change was refused; toggle_plan_mode says why.
            return;
        }
        self.plan_review.settled.insert(chat.clone(), entry.clone());
        let task_chat = chat.clone();
        let task = cx.spawn(async move |this, cx| {
            let chat = task_chat;
            // Only time spent on this chat counts: the message waits for the
            // user to come back rather than going to another chat.
            let mut waited = Duration::ZERO;
            let outcome = loop {
                let step = this
                    .update(cx, |composer, cx| {
                        let state = composer.state.read(cx);
                        if state.selected_chat.as_deref() != Some(chat.as_str()) {
                            return ApproveStep::Away;
                        }
                        if composer.plan_mode(cx) {
                            return ApproveStep::Done(ApproveOutcome::Withdrawn);
                        }
                        if composer.sending || composer.send_blocked(cx) {
                            return ApproveStep::Wait;
                        }
                        ApproveStep::Done(
                            if composer.send_reply(zuse_model::IMPLEMENT_PLAN_PROMPT.into(), cx) {
                                ApproveOutcome::Sent
                            } else {
                                ApproveOutcome::Unsent
                            },
                        )
                    })
                    .unwrap_or(ApproveStep::Done(ApproveOutcome::Sent));
                let pause = match step {
                    ApproveStep::Done(outcome) => break outcome,
                    ApproveStep::Away => Duration::from_millis(250),
                    ApproveStep::Wait if waited >= APPROVE_SEND_WAIT => {
                        break ApproveOutcome::Unsent;
                    }
                    ApproveStep::Wait => {
                        waited += APPROVE_POLL;
                        APPROVE_POLL
                    }
                };
                cx.background_executor().timer(pause).await;
            };
            let _ = this.update(cx, |composer, cx| {
                composer.finish_plan_approval(&chat, &entry, outcome, cx)
            });
        });
        self.plan_review.sending = Some((chat, task));
        cx.notify();
    }

    /// Settle Approve. An approval that never went out stays recoverable:
    /// turning plan mode back on brings the review back, and an unsent
    /// implement message waits in the empty composer to be sent by hand.
    fn finish_plan_approval(
        &mut self,
        chat: &str,
        entry: &str,
        outcome: ApproveOutcome,
        cx: &mut Context<Self>,
    ) {
        self.plan_review.sending = None;
        if outcome != ApproveOutcome::Sent
            && self.plan_review.settled.get(chat).map(String::as_str) == Some(entry)
        {
            self.plan_review.settled.remove(chat);
        }
        if outcome == ApproveOutcome::Unsent {
            if self.input.read(cx).text().trim().is_empty() {
                self.input.update(cx, |input, cx| {
                    input.set_text(zuse_model::IMPLEMENT_PLAN_PROMPT, cx)
                });
            }
            if self.failure.is_none() {
                self.failure = Some(
                    "Plan mode is off, but the plan was not sent to the agent yet. Send the message in the composer to start.".into(),
                );
                self.failure_key = Some(chat.to_owned());
            }
            self.focus_pending = true;
        }
        cx.notify();
    }

    /// Keep planning: plan mode stays on and the composer takes feedback.
    pub(super) fn keep_planning(&mut self, cx: &mut Context<Self>) {
        let Some((chat, entry)) = self.plan_review(cx) else {
            return;
        };
        self.plan_review.settled.insert(chat, entry);
        self.focus_pending = true;
        cx.notify();
    }

    fn on_plan_review_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let modified = event.keystroke.modifiers.platform || event.keystroke.modifiers.control;
        match event.keystroke.key.as_str() {
            "escape" => self.keep_planning(cx),
            "enter" if modified => self.approve_plan(cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    pub(super) fn render_plan_review(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.plan_review(cx)?;
        let theme = Theme::of(cx).clone();
        if self.input.focus_handle(cx).is_focused(window) {
            window.focus(&self.plan_review_focus, cx);
        }
        let card = div()
            .id("plan-review-card")
            .debug_selector(|| "plan-review-card".into())
            .role(Role::Group)
            .aria_label("Plan ready")
            .track_focus(&self.plan_review_focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                this.on_plan_review_key(event, cx)
            }))
            .w_full()
            .rounded(px(12.))
            .pl(px(12.))
            .pr(px(8.))
            .py(px(8.))
            .border_1()
            .border_color(theme.border.opacity(0.7))
            .bg(theme.surface_card)
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .size(px(24.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .bg(theme.accent.opacity(0.12))
                    .child(
                        icons::icon(icons::LIST)
                            .size(px(14.))
                            .text_color(theme.accent),
                    ),
            )
            .child(
                div()
                    .id("plan-review-title")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.))
                    .line_height(px(20.))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text_strong)
                    .tip("Approve turns plan mode off and starts on the plan. Keep planning to give feedback first.".to_owned())
                    .child("Plan ready"),
            )
            .child(
                popover::btn_ghost(&theme, "Keep planning", "plan-review-keep")
                    .id("plan-review-keep")
                    .debug_selector(|| "plan-review-keep".into())
                    .role(Role::Button)
                    .tab_index(0)
                    .h(px(28.))
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .text_size(px(11.))
                    .tip("Escape".to_owned())
                    .on_click(cx.listener(|this, _, _, cx| this.keep_planning(cx))),
            )
            .child(
                popover::btn_primary(&theme, "Approve")
                    .id("plan-review-approve")
                    .debug_selector(|| "plan-review-approve".into())
                    .role(Role::Button)
                    .tab_index(0)
                    .text_size(px(11.))
                    .tip("⌘ / Ctrl + Enter".to_owned())
                    .on_click(cx.listener(|this, _, _, cx| this.approve_plan(cx))),
            );
        Some(card.into_any_element())
    }

    #[cfg(any(test, feature = "browser-fixture"))]
    pub fn fixture_plan_review_shown(&self, cx: &App) -> bool {
        self.plan_review(cx).is_some()
    }
}
