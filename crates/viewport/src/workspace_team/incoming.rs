use super::*;
use crate::cloud_settings::kit;

#[derive(Default)]
pub(super) struct Invitations {
    pub(super) rows: Vec<Value>,
    pub(super) request: Option<u64>,
    loaded: bool,
    pub(super) error: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Onboarding {
    Choose,
    Create,
    Join,
}

impl TeamCard {
    pub(super) fn needs_team(&self) -> bool {
        self.selected_id().is_none() && self.workspaces_loaded && self.workspaces.is_empty()
    }

    pub(super) fn refresh_invitations(&mut self, cx: &mut Context<Self>) {
        if self.incoming.request.is_some()
            || matches!(
                self.pending,
                Some((_, Kind::AcceptInvitation | Kind::DeclineInvitation))
            )
        {
            return;
        }
        let Some((account, org)) = &self.owner else {
            return;
        };
        self.sequence = self.sequence.wrapping_add(1);
        self.incoming.request = Some(self.sequence);
        cx.emit(Request {
            id: self.sequence,
            method: methods::CLOUD_WORKSPACE_INVITATIONS_RECEIVED,
            params: json!({"expectedAccountId":account,"expectedOrganizationId":org}),
        });
        cx.notify();
    }

    pub(super) fn receive_invitations(
        &mut self,
        result: Result<Value, String>,
        cx: &mut Context<Self>,
    ) {
        self.incoming.request = None;
        match result {
            Ok(value) => {
                if let Some((account, org)) = &self.owner
                    && value["accountId"] == *account
                    && value["organizationId"] == json!(org)
                    && let Some(rows) = value["data"]["invitations"].as_array()
                {
                    self.incoming.rows = rows.clone();
                    self.incoming.loaded = true;
                    self.incoming.error = None;
                } else {
                    self.incoming.error = Some("Could not read invitations.".into());
                }
            }
            Err(error) => self.incoming.error = Some(error),
        }
        cx.notify();
    }

    pub(super) fn forget_invitation(&mut self, id: &Value) {
        self.incoming.rows.retain(|row| row["id"] != *id);
    }

    fn respond_to_invitation(&mut self, id: &str, join: bool, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        self.incoming.request = None;
        let (kind, method) = if join {
            (
                Kind::AcceptInvitation,
                methods::CLOUD_WORKSPACE_INVITATION_ACCEPT,
            )
        } else {
            (
                Kind::DeclineInvitation,
                methods::CLOUD_WORKSPACE_INVITATION_DECLINE,
            )
        };
        self.send(kind, method, json!({"invitationId":id}), cx);
    }

    pub(super) fn invitation_rows(&self, entity: &Entity<Self>, surface: &'static str) -> Div {
        let mut list = div().flex().flex_col();
        for (index, row) in self.incoming.rows.iter().enumerate() {
            let Some(id) = row["id"].as_str() else {
                continue;
            };
            let name = row["workspaceName"].as_str().unwrap_or("Workspace");
            let inviter = row["inviterName"].as_str().unwrap_or("a workspace admin");
            let role = super::style::role_label(row["role"].as_str().unwrap_or("member"));
            let seed = row["workspaceId"].as_str().unwrap_or(id);
            let join_entity = entity.clone();
            let decline_entity = entity.clone();
            let join_id = id.to_owned();
            let decline_id = id.to_owned();
            let join = kit::primary_button(
                SharedString::from(format!("{surface}-join-{id}")),
                "Join",
                self.pending.is_none(),
            )
            .on_click(move |_, _, cx| {
                join_entity.update(cx, |card, cx| {
                    card.respond_to_invitation(&join_id, true, cx)
                });
            });
            let decline = kit::quiet_button(
                SharedString::from(format!("{surface}-decline-{id}")),
                "Decline",
            )
            .on_click(move |_, _, cx| {
                decline_entity.update(cx, |card, cx| {
                    card.respond_to_invitation(&decline_id, false, cx)
                });
            });
            let actions = div()
                .flex()
                .flex_none()
                .gap(px(4.))
                .items_center()
                .child(decline)
                .child(join);
            list = list.child(kit::row_item(
                index == 0,
                Some(avatar(seed, name, 28.).into_any_element()),
                name.to_owned(),
                format!("Invited by {inviter} · {role}"),
                Some(actions.into_any_element()),
            ));
        }
        list
    }

    pub(super) fn pending_invitations(&self, cx: &Context<Self>) -> Option<Div> {
        (!self.incoming.rows.is_empty()).then(|| {
            kit::section(
                "Pending invitations",
                "",
                None,
                self.invitation_rows(&cx.entity(), "settings"),
            )
        })
    }

    pub(super) fn onboarding_section(&self, cx: &mut Context<Self>) -> Div {
        let selected = self.onboarding.unwrap_or(Onboarding::Choose);
        let cards = kit::choice_cards(
            [
                (
                    Onboarding::Create,
                    "Create a team",
                    "Start a workspace and invite people.",
                ),
                (
                    Onboarding::Join,
                    "Join a team",
                    "Accept an invitation to a workspace.",
                ),
            ]
            .into_iter()
            .map(|(choice, title, detail)| kit::Choice {
                title: title.into(),
                detail: detail.into(),
                selected: selected == choice,
                locked: None,
                action: Some(Box::new(cx.listener(move |card, _, _, cx| {
                    card.onboarding = Some(choice);
                    if choice == Onboarding::Join {
                        card.refresh_invitations(cx);
                    }
                    cx.notify();
                }))),
            })
            .collect(),
        );
        let body = div()
            .flex()
            .flex_col()
            .child(div().p(px(kit::INSET)).child(cards));
        let body = match selected {
            Onboarding::Choose => body,
            Onboarding::Create => body.child(
                s::row(false)
                    .flex_nowrap()
                    .child(
                        s::field()
                            .border_color(s::card_border())
                            .child(self.name.clone()),
                    )
                    .child(
                        kit::primary_button(
                            "workspace-create-confirm",
                            "Create team",
                            self.pending.is_none(),
                        )
                        .on_click(cx.listener(|card, _, _, cx| card.create_team(cx))),
                    ),
            ),
            Onboarding::Join if !self.incoming.rows.is_empty() => {
                body.child(self.invitation_rows(&cx.entity(), "onboarding"))
            }
            Onboarding::Join => {
                let (title, detail) = if self.incoming.error.is_some() {
                    ("Could not load invitations", "")
                } else if !self.incoming.loaded {
                    ("Loading invitations…", "")
                } else {
                    (
                        "No invitations yet",
                        "Ask a team admin to send an invite to your sign-in email.",
                    )
                };
                let refresh = self.incoming.request.is_none().then(|| {
                    kit::quiet_button("workspace-inbox-refresh", "Refresh")
                        .on_click(cx.listener(|card, _, _, cx| card.refresh_invitations(cx)))
                        .into_any_element()
                });
                body.child(kit::empty_state("automation-mail", title, detail, refresh))
            }
        };
        let done = (!self.needs_team()).then(|| {
            kit::quiet_button("workspace-onboarding-done", "Cancel")
                .on_click(cx.listener(|card, _, _, cx| {
                    card.onboarding = None;
                    cx.notify();
                }))
                .into_any_element()
        });
        kit::section("Create or join a team", "", done, body)
    }

    fn create_team(&mut self, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        let name = self.name.read(cx).value(cx).trim().to_owned();
        if name.is_empty() {
            return;
        }
        let key = match &self.create_intent {
            Some((previous, key)) if previous == &name => key.clone(),
            _ => format!("workspace-create:{}", uuid::Uuid::new_v4()),
        };
        self.create_intent = Some((name.clone(), key.clone()));
        self.send(
            Kind::Create,
            methods::CLOUD_WORKSPACE_CREATE,
            json!({"name":name,"idempotencyKey":key}),
            cx,
        );
    }
}
