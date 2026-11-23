//! Workspace defaults: how new cloud chats start. Owners and admins choose;
//! everyone else sees the choice.
use super::*;
use crate::cloud_settings::kit;
use crate::palette::rgb;
use crate::shell::BORDER;

pub(super) const PRIVATE: &str = "private";
pub(super) const WORKSPACE_VIEW: &str = "workspace-view";

/// Choices for "New chats start", with their explanations.
pub(super) const NEW_CHAT_CHOICES: [(&str, &str, &str); 2] = [
    (
        PRIVATE,
        "Private",
        "Only the person who starts a chat sees it until they share it.",
    ),
    (
        WORKSPACE_VIEW,
        "Workspace can read",
        "Everyone who can run chats can read new chats. Only the creator can write or change sharing.",
    ),
];

impl TeamCard {
    /// The workspace's "New chats start" setting (`private` until saved).
    pub(super) fn new_chat_sharing(&self) -> &str {
        match self.data["defaults"]["newChatSharing"].as_str() {
            Some(WORKSPACE_VIEW) => WORKSPACE_VIEW,
            _ => PRIVATE,
        }
    }

    pub(super) fn set_new_chat_sharing(&mut self, value: &'static str, cx: &mut Context<Self>) {
        if value == self.new_chat_sharing() || self.pending.is_some() {
            return;
        }
        let revision = self.data["defaults"]["revision"].as_i64().unwrap_or(0);
        self.admin_request(
            methods::CLOUD_WORKSPACE_DEFAULTS_UPDATE,
            json!({"newChatSharing":value,"expectedRevision":revision}),
            cx,
        );
    }

    /// A saved change replaces the defaults the team read returned.
    pub(super) fn defaults_reply(&mut self, method: &str, data: &Value) {
        if method == methods::CLOUD_WORKSPACE_DEFAULTS_UPDATE && data["newChatSharing"].is_string()
        {
            self.data["defaults"] = data.clone();
        }
    }

    /// "Defaults" section, or `None` outside a workspace or before the
    /// server reports the setting. One row: "New chats start" with a
    /// segmented Private | Workspace can read control, read-only for
    /// everyone but owners and admins.
    pub(super) fn defaults_section(&self, admin: bool, cx: &mut Context<Self>) -> Option<Div> {
        let defaults = &self.data["defaults"];
        if !defaults.is_object() {
            return None;
        }
        let editable = admin && defaults["available"] != false;
        let busy = self.pending.is_some();
        let current = self.new_chat_sharing().to_owned();
        let mut choices = div()
            .id("workspace-defaults")
            .role(Role::RadioGroup)
            .aria_label("New chats start")
            .flex_none()
            .flex()
            .items_center()
            .p(px(2.))
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(BORDER).opacity(0.6))
            .bg(s::frame_bg())
            .when(!editable, |v| v.opacity(0.6));
        for (value, label, _) in NEW_CHAT_CHOICES {
            let selected = current == value;
            let mut choice = s::choice(
                SharedString::from(format!("workspace-new-chat-{value}")),
                label,
                selected,
            )
            .flex()
            .items_center()
            .when(selected, |v| v.bg(s::card_bg()));
            if editable {
                choice = choice.on_click(cx.listener(move |this, _, _, cx| {
                    if !busy {
                        this.set_new_chat_sharing(value, cx)
                    }
                }));
            } else {
                choice = choice.cursor_default().tab_index(-1);
            }
            choices = choices.child(choice);
        }
        let detail = NEW_CHAT_CHOICES
            .iter()
            .find(|(value, _, _)| *value == current)
            .map(|(_, _, detail)| *detail)
            .unwrap_or_default();
        let tip = if editable {
            format!("{detail} Each chat's creator can still change access from Share.")
        } else {
            format!("{detail} Only owners and admins can change this.")
        };
        Some(kit::section(
            "Defaults",
            "",
            None,
            s::row(true)
                .flex_nowrap()
                .child(div().flex_1().min_w_0().child(kit::title_with_tip("New chats start", tip)))
                .child(choices),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::prelude::v1::test;

    #[gpui::test]
    fn defaults_are_read_from_the_team_reply_and_saved_by_admins(cx: &mut TestAppContext) {
        cx.update(crate::initialize);
        let window = cx.add_window(|window, cx| TeamCard::new(window, cx));
        let requests = std::rc::Rc::new(std::cell::RefCell::new(Vec::<(String, Value)>::new()));
        let sink = requests.clone();
        window
            .update(cx, |card, _, cx| {
                cx.subscribe_self(move |_, request: &Request, _| {
                    sink.borrow_mut()
                        .push((request.method.to_owned(), request.params.clone()));
                })
                .detach();
                card.owner = Some(("alice".into(), Some("team".into())));
                card.data = json!({"role":"admin","members":[],"invitations":[],"resources":[],
                    "defaults":{"newChatSharing":"private","revision":0,"available":true}});
                assert_eq!(card.new_chat_sharing(), PRIVATE);
                // Choosing the current value sends nothing.
                card.set_new_chat_sharing(PRIVATE, cx);
                assert!(card.pending.is_none());
                card.set_new_chat_sharing(WORKSPACE_VIEW, cx);
                let (id, kind) = card.pending.unwrap();
                assert!(kind == Kind::Admin(methods::CLOUD_WORKSPACE_DEFAULTS_UPDATE));
                card.receive(
                    id,
                    Ok(json!({"accountId":"alice","organizationId":"team",
                        "data":{"newChatSharing":"workspace-view","revision":1,"available":true}})),
                    cx,
                );
                assert_eq!(card.new_chat_sharing(), WORKSPACE_VIEW);
                assert_eq!(card.data["defaults"]["revision"], 1);
            })
            .unwrap();
        cx.run_until_parked();
        let requests = requests.borrow();
        let update = requests
            .iter()
            .find(|(method, _)| method == methods::CLOUD_WORKSPACE_DEFAULTS_UPDATE)
            .expect("defaults update sent");
        assert_eq!(update.1["newChatSharing"], "workspace-view");
        assert_eq!(update.1["expectedRevision"], 0);
        // The page renders for an admin and a member.
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.update(|window, cx| window.draw(cx).clear());
        window
            .update(&mut visual, |card, _, cx| {
                card.data["role"] = json!("member");
                cx.notify();
            })
            .unwrap();
        visual.update(|window, cx| window.draw(cx).clear());
    }
}
