//! The dialog that makes, changes and stops a chat's link, drawn from the
//! app's shared dialog parts ([`connect_dialog`](crate::connect_dialog)).
use super::link::{Change, Draft, expired, hours_with};
use super::render::{Choose, SelectSpec};
use super::*;
use crate::connect_dialog::{self as dialog, Kind as Look, Over};
use crate::onboarding::look;
use crate::workspace_team::{addresses::address_field, person};
use zuse_protocol::shared_chats::{DEFAULT_HOURS, Share};

/// A new link needs a moment before the chat's computer has it connected.
const NEW: i64 = 15_000;
/// People shown by their picture and name before the rest are counted.
const NAMES: usize = 2;
/// What a link's time can be, and what can be added to it.
const HOURS: [(&str, &str); 5] = [
    ("1", "1 hour"),
    ("24", "24 hours"),
    ("72", "3 days"),
    ("168", "7 days"),
    ("720", "30 days"),
];

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// "23 hours left".
fn time_left(expires_at: i64) -> String {
    let minutes = (expires_at - now()).max(0) / 60_000;
    let count = |n: i64, unit: &str| format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
    let left = match minutes {
        0 => return "Less than a minute left".into(),
        1..=59 => count(minutes, "minute"),
        // Just made for 24 hours reads as 24, not 23.
        60..=2879 => count((minutes + 30) / 60, "hour"),
        _ => count((minutes + 720) / 1440, "day"),
    };
    format!("{left} left")
}

/// "Until Jan 6, 11:02 AM": when a link ends that gets this many hours from now.
fn until(hours: u32) -> String {
    (chrono::Local::now() + chrono::Duration::hours(hours.into()))
        .format("Until %b %-d, %-I:%M %p")
        .to_string()
}

fn title(share: Option<&Share>) -> &'static str {
    match share {
        None => "Share chat",
        Some(share) if share.stopping => "Stopping the link",
        Some(share) if expired(share) => "This link has run out",
        Some(_) => "Chat shared",
    }
}
/// One line under the title: what sharing does, or where it stands.
fn standing(share: Option<&Share>) -> &'static str {
    match share {
        None => {
            "People can watch live. They see messages, commands and file paths, but not output or files."
        }
        Some(share) if share.stopping => "The link may still open until Zuse confirms it.",
        Some(share) if expired(share) => "Give it more time and the same link works again.",
        Some(share) if share.connected => "People can watch live, but can't write.",
        Some(share) if now() - share.created_at < NEW => "Getting the chat ready…",
        Some(_) => "Its computer is offline. People see the last copy.",
    }
}

/// What a choice is about on the left, the choice on the right.
fn row(label: impl Into<SharedString>, control: AnyElement) -> Div {
    div()
        .w_full()
        .min_h(px(30.))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .child(
            div()
                .flex_none()
                .text_size(px(13.))
                .text_color(look::text())
                .child(label.into()),
        )
        .child(control)
}

impl ChatSharing {
    pub(super) fn link_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Keys reach the dialog as soon as it opens, so Escape closes it.
        if !self.dialog_focused {
            self.dialog_focused = true;
            let focus = self.dialog_focus.clone();
            window.defer(cx, move |window, cx| window.focus(&focus, cx));
        }
        let share = self.share().cloned();
        let viewport = window.viewport_size();
        let rows = match &share {
            _ if self.link.is_none() => self
                .unreachable
                .is_none()
                .then(|| vec![dialog::waiting("chat-link-loading", "Loading…").into_any_element()])
                .unwrap_or_default(),
            Some(share) if share.stopping => Vec::new(),
            Some(share) => {
                let mut rows = self.audience_rows(cx);
                rows.push(self.time_row(Some(share), cx).into_any_element());
                if share.connected && !expired(share) {
                    rows.push(watchers(&share.watching).into_any_element());
                }
                rows
            }
            None => {
                let mut rows = self.audience_rows(cx);
                rows.push(self.time_row(None, cx).into_any_element());
                rows
            }
        };
        let problem = self
            .error
            .clone()
            .or_else(|| self.unreachable.clone())
            .or_else(|| self.ready(cx).err().flatten().map(str::to_owned));
        let card = dialog::card("chat-link-dialog", "Share chat")
            .track_focus(&self.dialog_focus)
            .max_h(viewport.height - px(48.))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    if this.menu.take().is_none() {
                        this.close(cx);
                    }
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .child(
                dialog::header(
                    None,
                    title(share.as_ref()),
                    standing(share.as_ref()),
                    Some(
                        look::close_button("chat-link-close")
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    ),
                )
                .flex_none(),
            )
            .child(
                // A long list of people scrolls, so the buttons stay in a short window.
                div()
                    .id("chat-link-body")
                    .flex_initial()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        dialog::body()
                            .gap(px(8.))
                            .children(rows)
                            .children(problem.map(|problem| {
                                look::error(problem).id("chat-link-error").role(Role::Alert)
                            })),
                    ),
            )
            .child(self.link_footer(share.as_ref(), cx).flex_none());
        dialog::modal("chat-link-scrim", viewport, Over::Window, card)
    }

    fn audience_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Draft { people, guests, .. } = self.draft();
        let choose: Choose = Rc::new(|this, value, cx| this.choose_people(value == "people", cx));
        let select = self.select(
            SelectSpec {
                id: "chat-link-audience".into(),
                key: Menu::Audience,
                current: if people { "people" } else { "anyone" }.into(),
                label: if people {
                    "Only people you add"
                } else {
                    "Anyone with the link"
                }
                .into(),
                width: 176.,
                options: vec![
                    (
                        "anyone",
                        "Anyone with the link".into(),
                        "No account, just a name.".into(),
                    ),
                    (
                        "people",
                        "Only people you add".into(),
                        "They sign in with their email address.".into(),
                    ),
                ],
                choose,
                remove: None,
            },
            true,
            cx,
        );
        let mut rows = vec![row("Who can watch", select).into_any_element()];
        if people {
            let view = cx.entity();
            let (remove, focus) = (view.clone(), view);
            rows.push(address_field(
                "chat-link-guests",
                &guests,
                self.address.clone(),
                Rc::new(move |index, cx| {
                    remove.update(cx, |this, cx| this.remove_guest(index, cx))
                }),
                move |cx| {
                    let input = focus.read(cx).address.clone();
                    input.update(cx, |input, cx| input.focus(cx));
                },
            ));
        }
        rows
    }

    /// How long a link is to work, for a new one or one that has run out, or
    /// what is left of it and more to add.
    fn time_row(&self, share: Option<&Share>, cx: &mut Context<Self>) -> Div {
        let running = share.filter(|share| !expired(share));
        let picked = self.draft().hours.unwrap_or(DEFAULT_HOURS).to_string();
        let ends = running.map_or(0, |share| share.expires_at);
        let label = if self.changing == Some(Change::Extend) {
            "Adding…"
        } else if running.is_some() {
            "Add time"
        } else {
            HOURS
                .iter()
                .find(|(value, _)| *value == picked)
                .map_or("", |(_, label)| label)
        };
        let adds = running.is_some();
        let choose: Choose = Rc::new(move |this, value, cx| {
            if let Ok(hours) = value.parse() {
                if adds {
                    this.extend_link(hours, cx);
                } else {
                    this.choose_hours(hours, cx);
                }
            }
        });
        let options = HOURS
            .iter()
            .map(|(value, label)| {
                let more = value.parse().unwrap_or(DEFAULT_HOURS);
                let label = if adds {
                    format!("+ {label}")
                } else {
                    (*label).to_owned()
                };
                (*value, label, until(hours_with(ends, more)).into())
            })
            .collect();
        let select = self.select(
            SelectSpec {
                id: "chat-link-time".into(),
                key: Menu::Time,
                current: if adds { String::new() } else { picked },
                label: label.into(),
                width: if adds { 112. } else { 176. },
                options,
                choose,
                remove: None,
            },
            true,
            cx,
        );
        match running {
            Some(share) => row(time_left(share.expires_at), select),
            None => row("Link works for", select),
        }
    }

    fn link_footer(&self, share: Option<&Share>, cx: &mut Context<Self>) -> Div {
        let idle = self.changing.is_none();
        let act = |id: &'static str,
                   label: &'static str,
                   enabled: bool,
                   run: fn(&mut Self, &mut Context<Self>),
                   cx: &mut Context<Self>| {
            dialog::button(id, label, Look::Primary, enabled)
                .when(enabled, |button| {
                    button.on_click(cx.listener(move |this, _, _, cx| run(this, cx)))
                })
                .into_any_element()
        };
        let Some(share) = share else {
            let making = self.changing == Some(Change::Make);
            return dialog::footer(
                None,
                vec![
                    dialog::button("chat-link-cancel", "Cancel", Look::Quiet, true)
                        .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
                        .into_any_element(),
                    act(
                        "chat-link-create",
                        if making { "Creating…" } else { "Create link" },
                        idle && self.link.is_some() && self.ready(cx).is_ok(),
                        Self::save_link,
                        cx,
                    ),
                ],
            );
        };
        let stopping = self.changing == Some(Change::Stop);
        if share.stopping {
            return dialog::footer(
                None,
                vec![act(
                    "chat-link-stop",
                    if stopping { "Stopping…" } else { "Try again" },
                    idle,
                    Self::stop_link,
                    cx,
                )],
            );
        }
        let over = expired(share);
        if !over && self.unsaved(cx) {
            let saving = self.changing == Some(Change::Save);
            return dialog::footer(
                None,
                vec![
                    dialog::button("chat-link-undo", "Cancel", Look::Quiet, true)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.forget_draft(cx);
                            cx.notify();
                        }))
                        .into_any_element(),
                    act(
                        "chat-link-save",
                        if saving { "Saving…" } else { "Save" },
                        idle && self.ready(cx).is_ok(),
                        Self::save_link,
                        cx,
                    ),
                ],
            );
        }
        let stop = dialog::link(
            "chat-link-stop",
            if stopping {
                "Stopping…"
            } else {
                "Stop sharing"
            },
        )
        .on_click(cx.listener(|this, _, _, cx| this.stop_link(cx)))
        .into_any_element();
        let main = if over {
            let opening = self.changing == Some(Change::Save);
            act(
                "chat-link-reopen",
                if opening {
                    "Opening…"
                } else {
                    "Open link again"
                },
                idle && self.ready(cx).is_ok(),
                Self::save_link,
                cx,
            )
        } else {
            act(
                "chat-link-copy",
                if self.copied.is_some() {
                    "Copied"
                } else {
                    "Copy link"
                },
                true,
                Self::copy_link,
                cx,
            )
        };
        dialog::footer(Some(stop), vec![main])
    }
}

/// Who is watching now, by the name they gave.
fn watchers(names: &[String]) -> Div {
    let mut said = names
        .iter()
        .take(NAMES)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    if names.is_empty() {
        said = "Nobody yet".into();
    } else if names.len() > NAMES {
        said.push_str(&format!(" and {} more", names.len() - NAMES));
    }
    let people = div()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(6.))
        .children(names.iter().take(NAMES).map(|name| person(name, name, 20.)))
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(px(13.))
                .text_color(look::muted())
                .child(crate::privacy::SensitiveText::new(said)),
        );
    row("Watching now", people.into_any_element())
}
