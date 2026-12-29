//! Inviting people: addresses typed or pasted into one field become chips,
//! each is sent as its own invitation in turn, and the outcome of every
//! address is shown once they have all landed. The settings dialog and
//! onboarding's "Invite your team" step share this.
use super::style::{person, small_primary, text_button};
use super::*;
use crate::assets::icon;
use crate::onboarding::look;
use std::collections::VecDeque;

/// What became of one address.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Outcome {
    Sent,
    AlreadyInvited,
    AlreadyMember,
    Failed(String),
}

#[derive(Default)]
pub(super) struct Draft {
    /// Addresses waiting to be sent, in the order they were typed.
    pub(super) chips: Vec<String>,
    queue: VecDeque<String>,
    current: Option<String>,
    pub(super) results: Vec<(String, Outcome)>,
    /// The invite dialog is open on the settings page.
    pub(super) open: bool,
}

/// Where inviting stands, for onboarding's primary button.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InviteStatus {
    /// Valid addresses ready to send.
    pub ready: usize,
    /// Typed entries that aren't email addresses.
    pub invalid: usize,
    pub sending: bool,
    /// Invitations that went out in the last send.
    pub sent: usize,
    /// Every address of the last send has an answer and none is waiting
    /// to be sent again.
    pub finished: bool,
    /// Another workspace request is in flight, so sending waits.
    pub busy: bool,
}

impl InviteStatus {
    /// A send can start now.
    pub fn can_send(&self) -> bool {
        self.ready > 0 && self.invalid == 0 && !self.sending && !self.busy
    }
    /// The heading once a send has finished, true to what went out.
    pub fn outcome_heading(&self) -> &'static str {
        if self.sent > 0 {
            "Invitations sent"
        } else {
            "No new invitations sent"
        }
    }
}

/// A person circle for an address, lettered from its name part.
pub(super) fn email_avatar(email: &str, size: f32) -> Div {
    let letter: String = email.chars().take(1).collect();
    person(email, &letter, size)
}

/// Characters that end an address while typing or pasting.
fn separator(c: char) -> bool {
    matches!(c, ',' | ';' | ' ' | '\n' | '\t' | '<' | '>')
}

/// A plausible email address: one `@`, something before it and a dotted domain.
pub(super) fn valid_email(email: &str) -> bool {
    let Some((local, domain)) = email.split_once('@') else {
        return false;
    };
    email.len() <= 254
        && !local.is_empty()
        && !domain.contains('@')
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !email.chars().any(|c| c.is_whitespace() || c.is_control())
}

impl Draft {
    /// Moves every finished address in `text` into chips and returns what is
    /// still being typed. With `all`, the last address counts as finished.
    pub(super) fn absorb(&mut self, text: &str, all: bool) -> String {
        let mut parts: Vec<&str> = text.split(separator).collect();
        let rest = if all { "" } else { parts.pop().unwrap_or("") };
        for part in parts {
            let email = part.trim().trim_matches(|c| c == '"' || c == '\'');
            if email.is_empty()
                || self
                    .chips
                    .iter()
                    .any(|chip| chip.eq_ignore_ascii_case(email))
            {
                continue;
            }
            self.chips.push(email.to_owned());
        }
        rest.to_owned()
    }
    pub(super) fn sending(&self) -> bool {
        self.current.is_some() || !self.queue.is_empty()
    }
    /// The answer for the address in flight.
    pub(super) fn landed(&mut self, result: Result<bool, String>) {
        if let Some(email) = self.current.take() {
            let outcome = match result {
                Ok(true) => Outcome::AlreadyInvited,
                Ok(false) => Outcome::Sent,
                Err(error) => Outcome::Failed(error),
            };
            self.results.push((email, outcome));
        }
    }
    /// A reconnect retired the request in flight: put its address back.
    pub(super) fn interrupt(&mut self) {
        let unsent: Vec<String> = self
            .current
            .take()
            .into_iter()
            .chain(self.queue.drain(..))
            .collect();
        for email in unsent {
            if !self.chips.contains(&email) {
                self.chips.push(email);
            }
        }
    }
}

impl TeamCard {
    /// The invite field, with Enter to finish an address (or send when the
    /// field is empty) and separators turning typed text into chips.
    pub(super) fn email_input(
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<TextInput>, Vec<Subscription>) {
        let input = cx.new(|cx| {
            TextInput::new("name@company.com", window, cx).with_single_line_metrics(14., 20.)
        });
        let changed = cx.subscribe(&input, |card, input, _: &crate::input::Changed, cx| {
            let text = input.read(cx).value(cx);
            if text.contains(separator) {
                let rest = card.invite.absorb(&text, false);
                input.update(cx, |input, cx| input.set_value(rest, cx));
            }
            cx.notify();
        });
        let submit = cx.subscribe(&input, |card, input, _: &crate::input::Submitted, cx| {
            let text = input.read(cx).value(cx);
            if text.trim().is_empty() {
                card.send_invitations(cx);
            } else {
                card.invite.absorb(&text, true);
                input.update(cx, |input, cx| input.set_value(String::new(), cx));
                cx.notify();
            }
        });
        (input, vec![changed, submit])
    }

    pub fn invite_status(&self, cx: &App) -> InviteStatus {
        let typed = self.email.read(cx).value(cx);
        let typed = typed.trim();
        let mut ready = self.invite.chips.iter().filter(|c| valid_email(c)).count();
        let mut invalid = self.invite.chips.len() - ready;
        // A typed address already in a chip is sent once.
        let duplicate = self
            .invite
            .chips
            .iter()
            .any(|chip| chip.eq_ignore_ascii_case(typed));
        if !typed.is_empty() && !duplicate {
            if valid_email(typed) {
                ready += 1;
            } else {
                invalid += 1;
            }
        }
        InviteStatus {
            ready,
            invalid,
            sending: self.invite.sending(),
            sent: self
                .invite
                .results
                .iter()
                .filter(|(_, outcome)| *outcome == Outcome::Sent)
                .count(),
            finished: !self.invite.results.is_empty()
                && !self.invite.sending()
                && self.invite.chips.is_empty(),
            busy: self.pending.is_some() && !self.invite.sending(),
        }
    }

    /// Sends an invitation to every chip (and what is still typed). People
    /// already here are answered without asking the server.
    pub fn send_invitations(&mut self, cx: &mut Context<Self>) {
        if self.invite.sending() || self.pending.is_some() {
            return;
        }
        let typed = self.email.read(cx).value(cx);
        self.invite.absorb(&typed, true);
        if self.invite.chips.is_empty() || self.invite.chips.iter().any(|c| !valid_email(c)) {
            cx.notify();
            return;
        }
        self.email
            .update(cx, |input, cx| input.set_value(String::new(), cx));
        let members: Vec<String> = self.data["members"]
            .as_array()
            .into_iter()
            .flatten()
            // Only people who are in now; a removed member can be invited back.
            .filter(|member| {
                member["status"]
                    .as_str()
                    .is_none_or(|status| status == "active")
            })
            .filter_map(|member| member["email"].as_str().map(str::to_lowercase))
            .collect();
        self.invite.results.clear();
        for email in std::mem::take(&mut self.invite.chips) {
            if members.contains(&email.to_lowercase()) {
                self.invite.results.push((email, Outcome::AlreadyMember));
            } else {
                self.invite.queue.push_back(email);
            }
        }
        self.send_next_invitation(cx);
    }

    /// Sends the next queued address, or refreshes the roster once all landed.
    pub(super) fn send_next_invitation(&mut self, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        if let Some(email) = self.invite.queue.pop_front() {
            self.invite.current = Some(email.clone());
            self.send(
                Kind::Invite,
                methods::CLOUD_WORKSPACE_INVITE,
                json!({"email": email}),
                cx,
            );
            if self.pending.is_none() {
                // Signed out underneath: nothing can be sent.
                self.invite.interrupt();
            }
            return;
        }
        if self.selected_org().is_some() {
            self.send(Kind::Team, methods::CLOUD_WORKSPACE_TEAM, json!({}), cx);
        }
        cx.notify();
    }

    /// Invites `email` again on its own, leaving the composer's addresses
    /// alone, and shows how it went in the invite dialog.
    pub(super) fn invite_again(&mut self, email: String, cx: &mut Context<Self>) {
        if self.invite.sending() || self.pending.is_some() {
            return;
        }
        self.invite.results.clear();
        self.invite.queue.push_back(email);
        self.invite.open = true;
        self.dialog_surface = Surface::Page;
        self.send_next_invitation(cx);
        cx.notify();
    }

    /// Clears the last send's results to invite more people.
    pub fn invite_more(&mut self, cx: &mut Context<Self>) {
        if self.invite.sending() {
            return;
        }
        self.invite.results.clear();
        self.email.update(cx, |input, cx| input.focus(cx));
        cx.notify();
    }

    /// The workspace menu's "Invite people": Settings → Workspace with the
    /// invite dialog open. The sidebar's setup checklist reuses it.
    pub fn invite_people(&mut self, cx: &mut Context<Self>) {
        self.open_settings_request(cx);
        self.open_invite(cx);
    }

    /// Someone besides this person is in the workspace, or was invited.
    pub fn has_invited_anyone(&self) -> bool {
        self.members().len() > 1
            || self.data["invitations"]
                .as_array()
                .is_some_and(|invitations| !invitations.is_empty())
    }

    pub(super) fn open_invite(&mut self, cx: &mut Context<Self>) {
        self.switcher_open = false;
        self.menu = None;
        if !self.invite.sending() {
            self.invite.results.clear();
        }
        self.invite.open = true;
        self.dialog_surface = Surface::Page;
        self.email.update(cx, |input, cx| input.focus(cx));
        cx.notify();
    }

    pub(super) fn close_invite(&mut self, cx: &mut Context<Self>) {
        self.invite.open = false;
        if !self.invite.sending() {
            self.invite.results.clear();
        }
        cx.notify();
    }

    fn remove_chip(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.invite.chips.len() {
            self.invite.chips.remove(index);
            cx.notify();
        }
    }

    /// The address field: chips, then the input, wrapping as it fills.
    pub fn invite_composer(view: &Entity<Self>, cx: &App) -> AnyElement {
        view.read(cx).composer(view)
    }

    fn composer(&self, view: &Entity<Self>) -> AnyElement {
        let state = self;
        let mut field = div()
            .id("workspace-invite-field")
            .w_full()
            .min_h(px(look::CONTROL_HEIGHT))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .px(px(10.))
            .py(px(7.))
            .rounded(px(look::RADIUS))
            .border_1()
            .border_color(look::hairline())
            .bg(look::surface())
            .cursor_text();
        for (index, chip) in state.invite.chips.iter().enumerate() {
            let valid = valid_email(chip);
            let remove = view.clone();
            let color = if valid {
                look::text()
            } else {
                s::destructive_text()
            };
            field = field.child(
                div()
                    .flex_none()
                    .h(px(26.))
                    .pl(px(3.))
                    .pr(px(3.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded(px(13.))
                    .border_1()
                    .border_color(if valid {
                        look::hairline()
                    } else {
                        s::destructive_text().opacity(0.4)
                    })
                    .bg(if valid {
                        s::frame_bg()
                    } else {
                        s::destructive_text().opacity(0.08)
                    })
                    .child(email_avatar(chip, 20.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(color)
                            .child(SensitiveText::new(chip.clone())),
                    )
                    .child(
                        div()
                            .id(("workspace-invite-chip-remove", index))
                            .role(Role::Button)
                            .aria_label(SharedString::from(format!("Remove {chip}")))
                            .size(px(18.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .cursor_pointer()
                            .hover(|v| v.bg(look::hairline()))
                            .child(icon("close").size(px(10.)).text_color(look::muted()))
                            .on_click(move |_, _, cx| {
                                remove.update(cx, |card, cx| card.remove_chip(index, cx))
                            }),
                    ),
            );
        }
        let focus = view.clone();
        field
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.))
                    .px(px(4.))
                    .child(state.email.clone()),
            )
            .on_click(move |_, _, cx| {
                focus.update(cx, |card, cx| {
                    card.email.update(cx, |input, cx| input.focus(cx))
                })
            })
            .into_any_element()
    }

    /// One line under the field: what is wrong, or how people join.
    pub fn invite_hint(&self, cx: &App) -> AnyElement {
        let status = self.invite_status(cx);
        if status.invalid > 0 {
            return look::error(if status.invalid == 1 {
                "One entry isn't an email address. Fix or remove it to send."
            } else {
                "Some entries aren't email addresses. Fix or remove them to send."
            })
            .into_any_element();
        }
        look::note(
            "Separate addresses with commas or paste a list. People join as Members; you can change roles once they're in.",
        )
        .into_any_element()
    }

    /// The outcome of the last send, one row per address.
    pub fn invite_results(view: &Entity<Self>, cx: &App) -> Option<AnyElement> {
        view.read(cx).results()
    }

    fn results(&self) -> Option<AnyElement> {
        let state = self;
        if state.invite.results.is_empty() && !state.invite.sending() {
            return None;
        }
        let mut rows = vec![];
        let waiting = state
            .invite
            .current
            .iter()
            .chain(state.invite.queue.iter())
            .map(|email| (email.clone(), None));
        let landed = state
            .invite
            .results
            .iter()
            .map(|(email, outcome)| (email.clone(), Some(outcome.clone())));
        for (index, (email, outcome)) in landed.chain(waiting).enumerate() {
            let (detail, mark) = match &outcome {
                None => (
                    "Sending…".to_owned(),
                    look::spinner(("workspace-invite-sending", index), 14.),
                ),
                Some(Outcome::Sent) => (
                    "Invitation sent".to_owned(),
                    icon("check-circle")
                        .size(px(16.))
                        .text_color(crate::cloud_settings::kit::accent())
                        .into_any_element(),
                ),
                Some(Outcome::AlreadyInvited) => (
                    "Already invited. They can still use their earlier email.".to_owned(),
                    icon("check-circle")
                        .size(px(16.))
                        .text_color(look::muted())
                        .into_any_element(),
                ),
                Some(Outcome::AlreadyMember) => (
                    "Already a member of this workspace".to_owned(),
                    icon("info-circle")
                        .size(px(16.))
                        .text_color(look::muted())
                        .into_any_element(),
                ),
                Some(Outcome::Failed(error)) => (
                    error.clone(),
                    icon("danger-triangle")
                        .size(px(16.))
                        .text_color(s::destructive_text())
                        .into_any_element(),
                ),
            };
            rows.push(
                look::list_row(
                    index == 0,
                    Some(email_avatar(&email, 32.).into_any_element()),
                    email,
                    detail,
                    Some(mark),
                )
                .into_any_element(),
            );
        }
        Some(look::card(rows).into_any_element())
    }

    /// The settings page's invite dialog: compose, then the outcome.
    pub(super) fn invite_dialog(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity();
        let status = self.invite_status(cx);
        let name = self.current_name();
        let mut card = look::dialog_card(520.)
            .id("workspace-invite-dialog")
            .role(Role::Dialog)
            .aria_label("Invite people")
            .p(px(24.))
            .gap(px(16.))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.close_invite(cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .line_height(px(26.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(look::text())
                                    .child(if status.finished {
                                        status.outcome_heading().to_owned()
                                    } else {
                                        format!("Invite people to {name}")
                                    }),
                            )
                            .child(look::note(if status.finished && status.sent > 0 {
                                "They'll get an email with a link to join. Pending invitations show under Members until they accept."
                            } else if status.finished {
                                "Nobody new was invited. Each address below says why."
                            } else {
                                "Teammates share this workspace's repositories, agents and billing. Their chats stay private until they share them."
                            })),
                    )
                    .child(
                        look::close_button("workspace-invite-close")
                            .on_click(cx.listener(|this, _, _, cx| this.close_invite(cx))),
                    ),
            );
        if status.finished || status.sending {
            card = card.children(self.results());
        } else {
            // Answers from a send that was cut short stay above what is left.
            card = card
                .children(self.results())
                .child(self.composer(&view))
                .child(self.invite_hint(cx));
            if self.data["billingRequired"] == false && self.role() == Some("owner") {
                card = card.child(
                    div()
                        .px(px(12.))
                        .py(px(10.))
                        .rounded(px(look::RADIUS))
                        .bg(s::frame_bg())
                        .child(look::note(
                            "If your plan charges per member, a seat is added as each person accepts.",
                        )),
                );
            }
        }
        let footer = div().flex().items_center().justify_end().gap(px(8.));
        let footer = if status.finished {
            footer
                .child(
                    text_button("workspace-invite-more", "Invite more")
                        .on_click(cx.listener(|this, _, _, cx| this.invite_more(cx))),
                )
                .child(
                    small_primary("workspace-invite-done", "Done", true)
                        .h(px(34.))
                        .on_click(cx.listener(|this, _, _, cx| this.close_invite(cx))),
                )
        } else {
            let enabled = status.can_send();
            let label = if status.sending {
                "Sending…".to_owned()
            } else if status.ready > 1 {
                format!("Send {} invitations", status.ready)
            } else {
                "Send invitation".to_owned()
            };
            footer
                .child(
                    text_button("workspace-invite-cancel", "Cancel")
                        .on_click(cx.listener(|this, _, _, cx| this.close_invite(cx))),
                )
                .child(
                    small_primary("workspace-invite-send", label, enabled)
                        .h(px(34.))
                        .when(enabled, |button| {
                            button.on_click(cx.listener(|this, _, _, cx| this.send_invitations(cx)))
                        }),
                )
        };
        card = card.child(footer);
        look::dialog("workspace-invite-scrim", window.viewport_size(), card)
    }
}
