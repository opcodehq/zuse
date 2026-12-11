use super::*;
use crate::cloud_settings::kit;
use zuse_protocol::workspace_account::WorkspaceId;

#[derive(Default)]
pub(super) struct Invitations {
    pub(super) rows: Vec<Value>,
    pub(super) request: Option<u64>,
    loaded: bool,
    pub(super) error: Option<String>,
}

/// A pending invitation into someone else's workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invitation {
    pub id: String,
    pub workspace: String,
    pub inviter: String,
}

/// What onboarding's workspace step reads and does through the card.
impl TeamCard {
    /// Invitations waiting for this account, oldest first.
    pub fn invitations(&self) -> Vec<Invitation> {
        self.incoming
            .rows
            .iter()
            .filter_map(|row| {
                Some(Invitation {
                    id: row["id"].as_str()?.to_owned(),
                    workspace: row["workspaceName"]
                        .as_str()
                        .unwrap_or("Workspace")
                        .to_owned(),
                    inviter: row["inviterName"]
                        .as_str()
                        .unwrap_or("a workspace admin")
                        .to_owned(),
                })
            })
            .collect()
    }
    /// The invitation and workspace lists have both answered.
    pub fn workspace_choices_loaded(&self) -> bool {
        (self.incoming.loaded || self.incoming.error.is_some()) && self.workspaces_loaded
    }
    /// A workspace is selected for this account, or it still works in its
    /// legacy personal space, which the engine moves into a workspace of its
    /// own in the background. Either way there is nothing to name.
    pub fn has_workspace(&self) -> bool {
        self.selected_id().is_some() || self.in_legacy_personal()
    }
    /// No organization is selected and the workspace list reports the
    /// account's legacy personal space (`{"id":"personal","legacy":true}`).
    fn in_legacy_personal(&self) -> bool {
        self.selected_id().is_none()
            && self.workspaces.iter().any(|row| {
                row["legacy"] == true
                    || row["id"].as_str().and_then(WorkspaceId::parse)
                        == Some(WorkspaceId::LegacyPersonal)
            })
    }
    /// False once the server reports workspaces are turned off.
    pub fn workspaces_available(&self) -> bool {
        self.available
    }
    /// A workspace request is in flight.
    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    pub fn accept_invitation(&mut self, id: &str, cx: &mut Context<Self>) {
        self.respond_to_invitation(id, true, cx);
    }
    /// Creates and selects a workspace named `name`, without opening setup.
    pub fn create_workspace(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.pending.is_some() || name.trim().is_empty() {
            return;
        }
        let name = name.trim().to_owned();
        self.name.update(cx, |input, cx| input.set_value(name, cx));
        self.create_quietly = true;
        self.create_team(cx);
        if self.pending.is_none() {
            self.create_quietly = false;
        }
    }
}

impl TeamCard {
    /// Signed in, with no workspace to work in yet.
    pub fn needs_team(&self) -> bool {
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

    /// The workspace name field; Enter creates the workspace.
    pub(super) fn name_input(
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<TextInput>, Subscription) {
        let input = cx.new(|cx| TextInput::new("Workspace name", window, cx));
        let submit = cx.subscribe(&input, |card, _, _: &crate::input::Submitted, cx| {
            card.create_team(cx)
        });
        (input, submit)
    }

    pub(super) fn open_create(&mut self, cx: &mut Context<Self>) {
        self.switcher_open = false;
        self.create_open = true;
        self.error = None;
        self.name.update(cx, |input, cx| input.focus(cx));
        cx.notify();
    }

    pub(super) fn close_create(&mut self, cx: &mut Context<Self>) {
        if matches!(self.pending, Some((_, Kind::Create))) {
            return;
        }
        self.create_open = false;
        cx.notify();
    }

    pub(super) fn create_team(&mut self, cx: &mut Context<Self>) {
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
