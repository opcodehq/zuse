//! A link to a chat that runs on a computer, for anyone who has it or for
//! certain people. The computer makes, serves and stops it
//! (`internal-docs/shared-chats.md`); `link_dialog` draws it.
use super::*;
use crate::workspace_team::addresses::{absorb, separator, valid_email};
use std::time::Duration;
use zuse_protocol::{
    methods,
    shared_chats::{Audience, DEFAULT_HOURS, MAX_HOURS, Share, ShareStatus, Update},
};

/// How often the open dialog asks who is watching, and the button.
const REFRESH: Duration = Duration::from_secs(3);
const GLANCE: Duration = Duration::from_secs(15);

/// The local chat the dialog manages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalChat {
    pub chat: String,
    /// The computer the chat runs on.
    pub device: String,
}

/// Requests the chat's own computer answers.
pub fn handles(method: &str) -> bool {
    matches!(
        method,
        methods::CHAT_LINK_STATUS | methods::SHARE_CHAT_LINK | methods::STOP_CHAT_LINK
    )
}

/// What a button in the dialog set off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Change {
    Make,
    Save,
    Extend,
    Stop,
}

/// Who the link is to open for, and how long a new one works, as chosen in the dialog.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Draft {
    pub people: bool,
    pub guests: Vec<String>,
    pub hours: Option<u32>,
}
impl Draft {
    fn of(audience: &Audience) -> Self {
        match audience {
            Audience::Anyone => Self::default(),
            Audience::People { guests } => Self {
                people: true,
                guests: guests.clone(),
                hours: None,
            },
        }
    }
    fn audience(&self) -> Audience {
        if self.people {
            Audience::People {
                guests: self.guests.clone(),
            }
        } else {
            Audience::Anyone
        }
    }
}

impl ChatSharing {
    /// The email field: separators and Enter turn what is typed into chips.
    pub(super) fn address_input(
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<TextInput>, Vec<Subscription>) {
        let input = cx.new(|cx| {
            TextInput::new("name@example.com", window, cx).with_single_line_metrics(14., 20.)
        });
        let changed = cx.subscribe(&input, |this, input, _: &crate::input::Changed, cx| {
            if input.read(cx).value(cx).contains(separator) {
                this.take_addresses(false, cx);
            }
            cx.notify();
        });
        let submit = cx.subscribe(&input, |this, _, _: &crate::input::Submitted, cx| {
            this.take_addresses(true, cx)
        });
        (input, vec![changed, submit])
    }
    fn take_addresses(&mut self, all: bool, cx: &mut Context<Self>) {
        let typed = self.address.read(cx).value(cx);
        let mut draft = self.draft();
        let rest = absorb(&mut draft.guests, &typed, all);
        self.draft = Some(draft);
        if rest != typed {
            self.address
                .update(cx, |input, cx| input.set_value(rest, cx));
        }
        cx.notify();
    }
    pub(super) fn forget_draft(&mut self, cx: &mut Context<Self>) {
        self.draft = None;
        self.dialog_focused = false;
        self.address
            .update(cx, |input, cx| input.set_value(String::new(), cx));
    }
    pub(super) fn share(&self) -> Option<&Share> {
        self.link.as_ref()?.share.as_ref()
    }
    /// What the dialog shows: the choice being made, or the one that is saved.
    pub(super) fn draft(&self) -> Draft {
        self.draft.clone().unwrap_or_else(|| {
            Draft::of(&self.share().map(|s| s.audience.clone()).unwrap_or_default())
        })
    }
    pub(super) fn choose_people(&mut self, people: bool, cx: &mut Context<Self>) {
        let mut draft = self.draft();
        draft.people = people;
        self.draft = Some(draft);
        self.error = None;
        if people {
            self.address.update(cx, |input, cx| input.focus(cx));
        }
        cx.notify();
    }
    pub(super) fn choose_hours(&mut self, hours: u32, cx: &mut Context<Self>) {
        let mut draft = self.draft();
        draft.hours = Some(hours);
        self.draft = Some(draft);
        cx.notify();
    }
    pub(super) fn remove_guest(&mut self, index: usize, cx: &mut Context<Self>) {
        let mut draft = self.draft();
        if index < draft.guests.len() {
            draft.guests.remove(index);
            self.draft = Some(draft);
            cx.notify();
        }
    }
    /// The choice differs from what the link does now.
    pub(super) fn unsaved(&self, cx: &App) -> bool {
        let draft = self.draft();
        let typed = draft.people && !self.address.read(cx).value(cx).trim().is_empty();
        typed
            || self
                .share()
                .is_some_and(|share| draft.audience() != share.audience)
    }
    /// Whether the choice can be saved, or what is wrong with it.
    pub(super) fn ready(&self, cx: &App) -> Result<(), Option<&'static str>> {
        let mut draft = self.draft();
        if !draft.people {
            return Ok(());
        }
        let wrong = |guests: &[String]| guests.iter().any(|guest| !valid_email(guest));
        if wrong(&draft.guests) {
            return Err(Some(
                "Some entries aren't email addresses. Fix or remove them.",
            ));
        }
        // One that is still being typed isn't wrong yet.
        absorb(&mut draft.guests, &self.address.read(cx).value(cx), true);
        if draft.guests.is_empty() || wrong(&draft.guests) {
            return Err(None);
        }
        Ok(())
    }

    /// People watching the chat's link now, if it has one that works.
    pub(super) fn watching(&self) -> Option<usize> {
        self.share()
            .filter(|share| !share.stopping && !expired(share))
            .map(|share| share.watching.len())
    }

    pub(super) fn open_link(&mut self, cx: &mut Context<Self>) {
        self.open = true;
        self.menu = None;
        // A change that is on its way still answers.
        if self.changing.is_none() {
            self.error = None;
            self.pending = None;
            self.ask_status(cx);
        }
        cx.notify();
    }

    /// Asks the chat's computer about its link, unless it is being asked.
    pub(super) fn ask_status(&mut self, cx: &mut Context<Self>) {
        self.ask_link(methods::CHAT_LINK_STATUS, Update::default(), cx);
    }
    fn ask_link(&mut self, method: &'static str, update: Update, cx: &mut Context<Self>) {
        let Subject::Local(local) = &self.subject else {
            return;
        };
        if self.pending.is_some() {
            return;
        }
        let mut params = json!(update);
        params["chatId"] = json!(local.chat);
        params["targetDeviceId"] = json!(local.device);
        self.sequence = self.sequence.wrapping_add(1);
        self.pending = Some((self.sequence, Kind::Link));
        cx.emit(Request {
            id: self.sequence,
            method,
            params,
        });
        cx.notify();
    }

    /// A button press wins over a refresh that is still on its way.
    fn act_on_link(&mut self, change: Change, update: Update, cx: &mut Context<Self>) {
        if self.changing.is_some() {
            return;
        }
        self.pending = None;
        self.error = None;
        self.changing = Some(change);
        let method = match change {
            Change::Stop => methods::STOP_CHAT_LINK,
            _ => methods::SHARE_CHAT_LINK,
        };
        self.ask_link(method, update, cx);
    }
    /// Makes the link for whoever is chosen, or saves the choice.
    pub(super) fn save_link(&mut self, cx: &mut Context<Self>) {
        if self.ready(cx).is_err() {
            return;
        }
        if self.draft().people {
            self.take_addresses(true, cx);
        }
        let change = if self.share().is_some() {
            Change::Save
        } else {
            Change::Make
        };
        // One that has run out only opens again with more time.
        let hours = self.draft().hours;
        let over = self.share().is_some_and(expired);
        let update = Update {
            hours: hours.or(over.then_some(DEFAULT_HOURS)),
            audience: Some(self.draft().audience()),
        };
        self.act_on_link(change, update, cx);
    }
    /// Adds this much time to what the link has left.
    pub(super) fn extend_link(&mut self, more: u32, cx: &mut Context<Self>) {
        let Some(share) = self.share() else {
            return;
        };
        let update = Update {
            hours: Some(hours_with(share.expires_at, more)),
            audience: None,
        };
        self.act_on_link(Change::Extend, update, cx);
    }
    pub(super) fn stop_link(&mut self, cx: &mut Context<Self>) {
        self.act_on_link(Change::Stop, Update::default(), cx);
    }

    pub(super) fn receive_link(&mut self, result: Result<Value, String>, cx: &mut Context<Self>) {
        let status = result.and_then(|value| {
            serde_json::from_value::<ShareStatus>(value)
                .map_err(|_| "Couldn't read this chat's link.".into())
        });
        let change = self.changing.take();
        match status {
            Ok(status) => {
                self.link = Some(status);
                self.unreachable = None;
                // A refresh leaves what a button press reported in place.
                if change.is_some() {
                    self.error = None;
                }
                if matches!(change, Some(Change::Make | Change::Save | Change::Stop)) {
                    self.draft = None;
                }
            }
            Err(error) => {
                let error = if error.to_lowercase().contains("unknown method") {
                    "Update Zuse on this chat's computer to share a link.".into()
                } else {
                    error
                };
                if change.is_some() {
                    self.error = Some(error);
                } else {
                    self.unreachable = Some(error);
                }
            }
        }
        self.refresh_soon(cx);
        cx.notify();
    }

    fn refresh_soon(&mut self, cx: &mut Context<Self>) {
        // Whoever opens the dialog again asks at once.
        if self.share().is_none() && !(self.open && self.unreachable.is_some()) {
            return;
        }
        let sequence = self.sequence;
        let wait = if self.open { REFRESH } else { GLANCE };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, cx| {
                if this.sequence == sequence {
                    this.ask_status(cx);
                }
            });
        })
        .detach();
    }
}

/// Hours from now for a link that gets `more` on top of what it has left. The
/// server takes whole hours, so a started one counts, and has a longest time.
pub(super) fn hours_with(expires_at: i64, more: u32) -> u32 {
    let left = (expires_at - chrono::Utc::now().timestamp_millis()).max(0);
    let left = u32::try_from((left + 3_599_999) / 3_600_000).unwrap_or(MAX_HOURS);
    left.saturating_add(more).min(MAX_HOURS)
}

pub(super) fn expired(share: &Share) -> bool {
    share.expires_at <= chrono::Utc::now().timestamp_millis()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::prelude::v1::test;

    fn chat(id: &str) -> Subject {
        Subject::Local(LocalChat {
            chat: id.into(),
            device: "laptop".into(),
        })
    }
    fn shared(audience: Audience, stopping: bool) -> Value {
        let share = Share {
            url: "https://app.example/j/1#secret".into(),
            expires_at: chrono::Utc::now().timestamp_millis() + 90 * 60_000,
            watching: vec!["Grace".into()],
            connected: true,
            stopping,
            audience,
            ..Default::default()
        };
        json!(ShareStatus { share: Some(share) })
    }

    #[gpui::test]
    fn a_link_is_made_copied_and_stopped_on_the_chats_own_computer(cx: &mut TestAppContext) {
        cx.update(crate::initialize);
        let window = cx.add_window(|window, cx| ChatSharing::new(window, cx));
        let requests = Rc::new(std::cell::RefCell::new(Vec::<(&str, Value)>::new()));
        let sink = requests.clone();
        window
            .update(cx, |card, _, cx| {
                cx.subscribe_self(move |_, request: &Request, _| {
                    sink.borrow_mut()
                        .push((request.method, request.params.clone()));
                })
                .detach();
                // The button says so once a chat is shared.
                card.set_subject(chat("one"), cx);
                assert_eq!(card.watching(), None);
                card.open_popover(cx);
                card.receive(card.sequence, Ok(json!({"share":null})), cx);
                // For certain people, once there is a proper address.
                card.choose_people(true, cx);
                card.choose_hours(168, cx);
                assert!(card.ready(cx).is_err());
                card.save_link(cx);
                assert!(card.changing.is_none());
                card.address
                    .update(cx, |input, cx| input.set_value("bob".into(), cx));
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |card, _, cx| {
                assert_eq!(card.ready(cx), Err(None), "still being typed");
                card.take_addresses(true, cx);
                assert!(matches!(card.ready(cx), Err(Some(_))));
                card.remove_guest(0, cx);
                card.address
                    .update(cx, |input, cx| input.set_value("bob@x.org".into(), cx));
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |card, _, cx| {
                card.save_link(cx);
                card.receive(card.sequence, Err("Sign in to Zuse.".into()), cx);
                assert_eq!(card.error.as_deref(), Some("Sign in to Zuse."));
                assert!(card.changing.is_none());
                // What was typed is still there to try again.
                card.save_link(cx);
                // Reopened before the answer came.
                card.close(cx);
                card.open_popover(cx);
                let people = Audience::People {
                    guests: vec!["bob@x.org".into()],
                };
                card.receive(card.sequence, Ok(shared(people, false)), cx);
                assert!(card.error.is_none());
                assert_eq!(card.watching(), Some(1));
                card.copy_link(cx);
            })
            .unwrap();
        cx.run_until_parked();
        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()),
            Some("https://app.example/j/1#secret".into())
        );
        window
            .update(cx, |card, _, cx| {
                assert!(!card.unsaved(cx));
                // A failed refresh keeps what is known.
                card.pending = None;
                card.ask_status(cx);
                card.receive(card.sequence, Err("offline".into()), cx);
                assert!(card.error.is_none() && card.link.is_some());
                assert_eq!(card.unreachable.as_deref(), Some("offline"));
                card.extend_link(168, cx);
                card.receive(card.sequence, Ok(shared(Audience::Anyone, false)), cx);
                assert!(card.unreachable.is_none());
                card.stop_link(cx);
                let stop = card.sequence;
                // Another chat was opened before the answer came.
                card.set_subject(chat("two"), cx);
                card.receive(stop, Ok(shared(Audience::Anyone, true)), cx);
                assert!(card.link.is_none() && card.changing.is_none());
            })
            .unwrap();
        cx.run_until_parked();
        let requests = requests.borrow();
        let one = |mut more: Value| {
            more["chatId"] = json!("one");
            more["targetDeviceId"] = json!("laptop");
            more
        };
        let status = (methods::CHAT_LINK_STATUS, one(json!({})));
        let audience = json!({"type":"people","guests":["bob@x.org"]});
        let make = (
            methods::SHARE_CHAT_LINK,
            one(json!({"hours":168,"audience":audience})),
        );
        assert_eq!(
            requests[..7],
            [
                // Once for the button, and again as the dialog opens.
                status.clone(),
                status.clone(),
                make.clone(),
                make,
                status,
                (methods::SHARE_CHAT_LINK, one(json!({"hours":170}))),
                (methods::STOP_CHAT_LINK, one(json!({}))),
            ]
        );
    }
}
