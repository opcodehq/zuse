//! Invitations into other people's workspaces, and naming a new one.
use super::style::{expiry, role_label};
use super::*;
use crate::onboarding::look;

#[derive(Default)]
pub(super) struct Invitations {
    pub(super) rows: Vec<Value>,
    pub(super) request: Option<u64>,
    loaded: bool,
    pub(super) error: Option<String>,
    /// The invitation a Join or Decline is waiting on.
    pub(super) responding: Option<String>,
}

/// A pending invitation into someone else's workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invitation {
    pub id: String,
    pub workspace: String,
    pub inviter: String,
    /// "Member", "Admin"…
    pub role: String,
    /// "Expires in 3 days", when the server says.
    pub expires: Option<String>,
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
                    role: role_label(row["role"].as_str().unwrap_or("member")).to_owned(),
                    expires: row["expiresAt"].as_str().and_then(expiry),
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
        self.selected_org().is_some() || self.in_legacy_personal()
    }
    /// No organization is selected and the workspace list reports the
    /// account's legacy personal space (`{"id":"personal","legacy":true}`).
    pub(super) fn in_legacy_personal(&self) -> bool {
        self.selected_org().is_none() && self.workspaces.iter().any(is_legacy_personal)
    }
    /// False once the server reports workspaces are turned off.
    pub fn workspaces_available(&self) -> bool {
        self.available
    }
    /// A workspace request is in flight.
    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }
    /// The invitation a Join is waiting on.
    pub fn joining(&self) -> Option<&str> {
        matches!(self.pending, Some((_, Kind::AcceptInvitation)))
            .then_some(self.incoming.responding.as_deref())
            .flatten()
    }
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    /// Joins from onboarding, which continues on its own afterwards.
    pub fn accept_invitation(&mut self, id: &str, cx: &mut Context<Self>) {
        self.respond_to_invitation(id, true, cx);
        if matches!(self.pending, Some((_, Kind::AcceptInvitation))) {
            self.create_quietly = true;
        }
    }
    /// Creates and selects a workspace named `name`, without opening setup.
    pub fn create_workspace(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.pending.is_some() || name.trim().is_empty() {
            return;
        }
        let name = name.trim().to_owned();
        self.name
            .update(cx, |input, cx| input.set_value(name.clone(), cx));
        self.create_quietly = true;
        self.create_named(name, cx);
        if self.pending.is_none() {
            self.create_quietly = false;
        }
    }
    /// The workspace just created or joined, and whether it was joined.
    pub fn welcome(&self) -> Option<(String, bool)> {
        self.welcome
            .as_ref()
            .map(|welcome| (welcome.name.clone(), welcome.joined))
    }
}

impl TeamCard {
    /// Signed in, with no workspace to work in yet.
    pub fn needs_team(&self) -> bool {
        self.selected_org().is_none() && self.workspaces_loaded && self.workspaces.is_empty()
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
                    self.incoming.error = Some("Couldn't check for invitations.".into());
                }
            }
            Err(error) => self.incoming.error = Some(friendly(&error)),
        }
        cx.notify();
    }

    pub(super) fn forget_invitation(&mut self, id: &Value) {
        self.incoming.rows.retain(|row| row["id"] != *id);
    }

    /// Who sent the invitation `id`, for the welcome.
    pub(super) fn inviter_of(&self, id: &Value) -> Option<String> {
        self.incoming
            .rows
            .iter()
            .find(|row| row["id"] == *id)
            .and_then(|row| row["inviterName"].as_str())
            .map(str::to_owned)
    }

    /// Why a Join or Decline failed, naming the workspace. An invitation
    /// that is gone (expired, withdrawn, already used) leaves the list.
    pub(super) fn response_error(&mut self, kind: Kind, error: &str) -> String {
        let id = self.incoming.responding.take();
        let row = id
            .as_ref()
            .and_then(|id| self.incoming.rows.iter().find(|row| row["id"] == *id))
            .cloned();
        let workspace = row
            .as_ref()
            .and_then(|row| row["workspaceName"].as_str())
            .unwrap_or("this workspace")
            .to_owned();
        let inviter = row
            .as_ref()
            .and_then(|row| row["inviterName"].as_str())
            .unwrap_or("the person who invited you")
            .to_owned();
        let lower = error.to_lowercase();
        if lower.contains("no longer available") || lower.contains("not found") {
            if let Some(id) = id {
                self.forget_invitation(&json!(id));
            }
            return format!(
                "The invitation to {workspace} has expired or was withdrawn. Ask {inviter} to send a new one."
            );
        }
        if lower.contains("seat") && lower.contains("payment") {
            return format!(
                "Your seat in {workspace} is waiting on the owner's payment. Try again once it's paid."
            );
        }
        if kind == Kind::DeclineInvitation {
            return format!(
                "Couldn't decline the invitation to {workspace}. {}",
                friendly(error)
            );
        }
        format!("Couldn't join {workspace}. {}", friendly(error))
    }

    pub(super) fn respond_to_invitation(&mut self, id: &str, join: bool, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        self.incoming.request = None;
        self.incoming.responding = Some(id.to_owned());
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

    /// Invitation rows with Decline and Join, for the switcher menu and the
    /// settings page. `compact` drops the expiry line for the menu.
    pub(super) fn invitation_rows(
        &self,
        entity: &Entity<Self>,
        surface: &'static str,
        compact: bool,
    ) -> Vec<AnyElement> {
        let mut rows = vec![];
        for (index, invitation) in self.invitations().into_iter().enumerate() {
            let busy = self.pending.is_some();
            let joining = self.joining() == Some(invitation.id.as_str());
            let join_entity = entity.clone();
            let decline_entity = entity.clone();
            let join_id = invitation.id.clone();
            let decline_id = invitation.id.clone();
            let join = super::style::small_primary(
                SharedString::from(format!("{surface}-join-{}", invitation.id)),
                if joining { "Joining…" } else { "Join" },
                !busy,
            )
            .when(!busy, |button| {
                button.on_click(move |_, _, cx| {
                    join_entity.update(cx, |card, cx| {
                        card.respond_to_invitation(&join_id, true, cx)
                    });
                })
            });
            let decline = super::style::text_button(
                SharedString::from(format!("{surface}-decline-{}", invitation.id)),
                "Decline",
            )
            .when(!busy, |button| {
                button.on_click(move |_, _, cx| {
                    decline_entity.update(cx, |card, cx| {
                        card.respond_to_invitation(&decline_id, false, cx)
                    });
                })
            });
            let mut detail = if compact {
                format!("From {}", invitation.inviter)
            } else {
                format!("{} invited you as {}", invitation.inviter, invitation.role)
            };
            if !compact && let Some(expires) = &invitation.expires {
                detail.push_str(&format!(" · {expires}"));
            }
            rows.push(
                super::style::list_row(
                    index == 0,
                    Some(avatar(&invitation.id, &invitation.workspace, 32.).into_any_element()),
                    invitation.workspace.clone(),
                    detail,
                    Some(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(decline)
                            .child(join)
                            .into_any_element(),
                    ),
                )
                .when(compact, |row| row.px(px(8.)).min_h(px(52.)))
                .into_any_element(),
            );
        }
        rows
    }

    /// "You're invited" above the settings page.
    pub(super) fn pending_invitations(&self, cx: &Context<Self>) -> Option<Div> {
        let rows = self.invitation_rows(&cx.entity(), "settings", false);
        (!rows.is_empty()).then(|| {
            super::style::section(
                "Invitations",
                Some(
                    super::style::count_label(if rows.len() == 1 {
                        "1 waiting".into()
                    } else {
                        format!("{} waiting", rows.len())
                    })
                    .into_any_element(),
                ),
                look::card(rows),
            )
        })
    }

    /// The workspace name field; Enter creates the workspace.
    pub(super) fn name_input(
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<TextInput>, Subscription) {
        let input =
            cx.new(|cx| TextInput::new("Acme Inc.", window, cx).with_single_line_metrics(14., 20.));
        let submit = cx.subscribe(&input, |card, _, _: &crate::input::Submitted, cx| {
            card.create_team(cx)
        });
        (input, submit)
    }

    /// Opens "Create a workspace" on the surface that asked.
    pub(super) fn open_create_on(&mut self, surface: Surface, cx: &mut Context<Self>) {
        self.switcher_open = false;
        self.create_open = true;
        self.dialog_surface = surface;
        self.error = None;
        self.name.update(cx, |input, cx| {
            input.set_value(String::new(), cx);
            input.focus(cx)
        });
        cx.notify();
    }

    pub(super) fn open_create(&mut self, cx: &mut Context<Self>) {
        self.open_create_on(Surface::Switcher, cx);
    }

    pub(super) fn close_create(&mut self, cx: &mut Context<Self>) {
        if matches!(self.pending, Some((_, Kind::Create))) {
            return;
        }
        self.create_open = false;
        self.error = None;
        cx.notify();
    }

    pub(super) fn create_team(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value(cx).trim().to_owned();
        self.create_named(name, cx);
    }

    pub(super) fn create_named(&mut self, name: String, cx: &mut Context<Self>) {
        if self.pending.is_some() || name.is_empty() {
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
