//! Shared native/browser workspace settings. Hosts transport requests; replies are scope fenced.
use crate::input::TextInput;
use crate::settings_style as s;
use gpui::{prelude::*, *};
use serde_json::{Value, json};
use zuse_protocol::methods;
mod admin;
mod automation;
mod defaults;
mod incoming;
mod style;
mod view;
/// Monogram avatar shared with the chat Share popover.
pub(crate) use style::avatar;
pub use view::AccountMenu;

fn button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    s::button(id, label).self_start()
}

/// Local host navigation, never forwarded to the engine or account API.
pub const OPEN_SETTINGS: &str = "ui.workspace.settings";
/// Local host navigation to where model connections are added (Cloud → Agents).
/// `params.scope` is `"personal"` or `"workspace"`; never forwarded.
pub const OPEN_CONNECTIONS: &str = "ui.workspace.connections";
/// Local host navigation to the new workspace's setup (Cloud overview), shown
/// right after creating it. Never forwarded.
pub const OPEN_SETUP: &str = "ui.workspace.setup";
pub struct Request {
    pub id: u64,
    pub method: &'static str,
    pub params: Value,
}
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    List,
    Team,
    Mutation,
    Preview,
    Create,
    AcceptInvitation,
    DeclineInvitation,
    Select,
    Admin(&'static str),
}
/// The legacy personal workspace's id in workspace lists (docs/adr/0001).
pub const LEGACY_PERSONAL: &str = zuse_protocol::workspace_account::WorkspaceId::LEGACY_PERSONAL;
/// Whether a workspace-list row is the account's legacy personal workspace.
pub(crate) fn is_legacy_personal(row: &Value) -> bool {
    row["legacy"] == true || row["id"].as_str() == Some(LEGACY_PERSONAL)
}
pub struct TeamCard {
    owner: Option<(String, Option<String>)>,
    /// The signed-in account's name, which labels its legacy personal workspace.
    account_name: Option<String>,
    workspaces: Vec<Value>,
    workspaces_loaded: bool,
    incoming: incoming::Invitations,
    create_open: bool,
    /// False once the cloud reports team workspaces are turned off.
    available: bool,
    data: Value,
    error: Option<String>,
    pending: Option<(u64, Kind)>,
    sequence: u64,
    email: Entity<TextInput>,
    name: Entity<TextInput>,
    _name_submit: Subscription,
    confirmation: Option<(String, &'static str, Value)>,
    member_preview: Option<(String, Value)>,
    create_intent: Option<(String, String)>,
    reset_inputs: bool,
    switcher_open: bool,
    menu: Option<String>,
    switcher_index: usize,
    switcher_focus: FocusHandle,
    administration: std::collections::BTreeMap<&'static str, Value>,
    admin_intents: std::collections::BTreeMap<&'static str, (Value, String)>,
    rename: Entity<TextInput>,
    automation: automation::Form,
}
impl EventEmitter<Request> for TeamCard {}
impl TeamCard {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (name, name_submit) = Self::name_input(window, cx);
        Self {
            automation: automation::Form::new(window, cx),
            owner: None,
            account_name: None,
            workspaces: vec![],
            workspaces_loaded: false,
            incoming: Default::default(),
            create_open: false,
            available: true,
            data: Value::Null,
            error: None,
            pending: None,
            sequence: 0,
            email: cx.new(|cx| TextInput::new("Invite by email address", window, cx)),
            name,
            _name_submit: name_submit,
            confirmation: None,
            member_preview: None,
            create_intent: None,
            reset_inputs: false,
            switcher_open: false,
            menu: None,
            switcher_index: 0,
            switcher_focus: cx.focus_handle(),
            administration: Default::default(),
            admin_intents: Default::default(),
            rename: cx.new(|cx| TextInput::new("Workspace name", window, cx)),
        }
    }
    /// The signed-in account's display name (or email), shown on its legacy
    /// personal workspace's row.
    pub fn set_account_name(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        let name = name.filter(|name| !name.trim().is_empty());
        if self.account_name != name {
            self.account_name = name;
            cx.notify();
        }
    }
    pub fn set_owner(&mut self, owner: Option<(String, Option<String>)>, cx: &mut Context<Self>) {
        if self.owner == owner {
            return;
        }
        self.owner = owner;
        self.switcher_open = false;
        self.menu = None;
        self.administration.clear();
        self.admin_intents.clear();
        self.workspaces.clear();
        self.workspaces_loaded = false;
        self.incoming = Default::default();
        self.create_open = false;
        self.available = true;
        self.data = Value::Null;
        self.pending = None;
        self.error = None;
        self.confirmation = None;
        self.member_preview = None;
        self.create_intent = None;
        // Drafts can include another account's email address. Retire them on identity changes.
        self.reset_inputs = true;
        self.refresh_workspace_settings(cx);
        cx.notify();
    }
    /// Reissue only the read admission after the host verifies its foreground.
    /// Retire a request emitted during the preceding connection handoff, while
    /// preserving this workspace's unsaved administration inputs.
    pub fn reconnect_owner(
        &mut self,
        owner: Option<(String, Option<String>)>,
        cx: &mut Context<Self>,
    ) {
        if self.owner != owner {
            self.set_owner(owner, cx);
            return;
        }
        self.pending = None;
        self.incoming.request = None;
        self.error = None;
        self.refresh_workspace_settings(cx);
    }
    pub fn refresh_workspace_settings(&mut self, cx: &mut Context<Self>) {
        self.request_list(cx);
        self.refresh_invitations(cx);
    }
    /// Every workspace, the legacy personal one included, in one list.
    fn request_list(&mut self, cx: &mut Context<Self>) {
        self.send(
            Kind::List,
            methods::CLOUD_WORKSPACE_LIST,
            json!({"includePersonal":true}),
            cx,
        );
    }
    pub fn toggle_switcher(&mut self, cx: &mut Context<Self>) {
        if !self.switcher_open {
            self.refresh_invitations(cx);
            let selected = self.selected_id();
            self.switcher_index = selected
                .and_then(|selected| {
                    self.workspaces
                        .iter()
                        .position(|row| row["id"].as_str() == Some(selected))
                })
                .unwrap_or(0);
        }
        self.switcher_open = !self.switcher_open;
        cx.notify();
    }
    pub fn focus_switcher(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.switcher_focus, cx);
    }
    /// Select a workspace by its list id: `personal` or an organization id.
    /// Returns false while another workspace request is still in flight.
    pub fn select_workspace(&mut self, id: String, cx: &mut Context<Self>) -> bool {
        if self.pending.is_some() {
            cx.notify();
            return false;
        }
        if self.selected_id() != Some(id.as_str()) {
            self.send(
                Kind::Select,
                methods::SELECT_ORG,
                json!({"organizationId":id}),
                cx,
            );
        }
        self.switcher_open = false;
        cx.notify();
        true
    }
    fn switcher_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let len = self.workspaces.len();
        match event.keystroke.key.as_str() {
            "escape" => self.switcher_open = false,
            "down" if len > 0 => {
                self.switcher_open = true;
                self.switcher_index = (self.switcher_index + 1) % len;
            }
            "up" if len > 0 => {
                self.switcher_open = true;
                self.switcher_index = (self.switcher_index + len - 1) % len;
            }
            "home" if self.switcher_open => self.switcher_index = 0,
            "end" if self.switcher_open => self.switcher_index = len.saturating_sub(1),
            "enter" | "space" if !event.is_held => {
                if !self.switcher_open {
                    self.switcher_open = true;
                } else if let Some(id) = self
                    .workspaces
                    .get(self.switcher_index)
                    .and_then(|row| row["id"].as_str())
                    .map(str::to_owned)
                {
                    self.select_workspace(id, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
    /// Active workspace members visible to this account's billing view.
    pub fn members(&self) -> Vec<(String, String)> {
        self.data["billingMembers"]
            .as_array()
            .or_else(|| self.data["members"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|member| {
                if member["status"]
                    .as_str()
                    .is_some_and(|status| status != "active")
                {
                    return None;
                }
                let id = member["id"].as_str()?.to_owned();
                let name = member["displayName"]
                    .as_str()
                    .filter(|name| !name.is_empty())
                    .or(member["email"].as_str())
                    .unwrap_or("Workspace member")
                    .to_owned();
                Some((id, name))
            })
            .collect()
    }
    /// The signed-in account and selected organization, when known.
    pub fn scope(&self) -> Option<(String, Option<String>)> {
        self.owner.clone()
    }
    /// Name of the selected organization workspace, when one is selected and listed.
    pub fn selected_workspace_name(&self) -> Option<String> {
        let selected = self.selected_org()?;
        self.workspaces
            .iter()
            .find(|row| row["id"].as_str() == Some(selected))
            .and_then(|row| row["name"].as_str())
            .map(str::to_owned)
    }
    /// The role confirmed for the selected workspace's current identity.
    pub fn selected_workspace_role(&self) -> Option<&str> {
        self.data["role"].as_str()
    }
    pub fn billing_restricted(&self) -> bool {
        self.selected_workspace_role()
            .and_then(zuse_protocol::workspace_account::WorkspaceRole::parse)
            .is_some_and(|role| !role.can_bill())
    }
    pub fn current_name(&self) -> String {
        let Some(selected) = self.selected_id() else {
            return "On this computer".into();
        };
        self.workspaces
            .iter()
            .find(|row| row["id"].as_str() == Some(selected))
            .map(|row| self.workspace_name(row))
            .unwrap_or_else(|| {
                if selected == LEGACY_PERSONAL {
                    self.personal_name()
                } else {
                    "Workspace".into()
                }
            })
    }
    /// A row's label. The legacy personal workspace has no name of its own;
    /// it reads as the signed-in account's name.
    pub(crate) fn workspace_name(&self, row: &Value) -> String {
        row["name"]
            .as_str()
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                if is_legacy_personal(row) {
                    self.personal_name()
                } else {
                    "Workspace".into()
                }
            })
    }
    fn personal_name(&self) -> String {
        self.account_name
            .clone()
            .unwrap_or_else(|| "Personal".into())
    }
    fn send(
        &mut self,
        kind: Kind,
        method: &'static str,
        mut params: Value,
        cx: &mut Context<Self>,
    ) {
        if self.pending.is_some() {
            return;
        }
        let Some((account, org)) = &self.owner else {
            return;
        };
        if method != methods::SELECT_ORG {
            params["expectedAccountId"] = json!(account);
            params["expectedOrganizationId"] = json!(org);
        }
        self.sequence = self.sequence.wrapping_add(1);
        self.pending = Some((self.sequence, kind));
        self.error = None;
        cx.emit(Request {
            id: self.sequence,
            method,
            params,
        });
        cx.notify();
    }
    pub fn receive(&mut self, id: u64, result: Result<Value, String>, cx: &mut Context<Self>) {
        if self.incoming.request == Some(id) {
            self.receive_invitations(result, cx);
            return;
        }
        let Some((expected, kind)) = self.pending else {
            return;
        };
        if expected != id {
            return;
        }
        self.pending = None;
        let value = match result {
            Ok(value) => value,
            Err(error) if error == zuse_protocol::workspace_account::WORKSPACES_UNAVAILABLE => {
                self.available = false;
                self.create_open = false;
                self.workspaces_loaded = true;
                cx.notify();
                return;
            }
            Err(error) => {
                if kind == Kind::Preview {
                    self.member_preview = None;
                    self.confirmation = None;
                }
                if kind == Kind::Mutation
                    && error.to_lowercase().contains("billing preview changed")
                {
                    if let Some((_, method, mut body)) = self.confirmation.take() {
                        if method == methods::CLOUD_WORKSPACE_MEMBER_UPDATE {
                            if let Some(object) = body.as_object_mut() {
                                object.remove("expectedPreview");
                            }
                            let question = body["role"]
                                .as_str()
                                .map(|role| format!("Change this member's role to {role}?"))
                                .unwrap_or_else(|| {
                                    "Remove this member? Their running work stops and they lose access.".into()
                                });
                            self.preview_member(question, body, cx);
                            self.error = Some(
                                "Billing changed. Review the refreshed terms before confirming."
                                    .into(),
                            );
                            return;
                        }
                    }
                }
                self.error = Some(error);
                cx.notify();
                return;
            }
        };
        if kind != Kind::Select {
            let Some((account, org)) = &self.owner else {
                return;
            };
            if value["accountId"] != *account || value["organizationId"] != json!(org) {
                self.error = Some("Workspace changed. Refresh to continue.".into());
                cx.notify();
                return;
            }
        }
        let data = if kind == Kind::Admin(methods::CLOUD_CONTEXT) {
            &value
        } else {
            &value["data"]
        };
        match kind {
            Kind::List => {
                match data["workspaces"].as_array() {
                    Some(rows) => {
                        self.workspaces = rows.clone();
                        // A server that predates listing it still serves the
                        // legacy personal workspace; it is always first.
                        if !self.workspaces.iter().any(is_legacy_personal) {
                            self.workspaces.insert(
                                0,
                                json!({"id":LEGACY_PERSONAL,"legacy":true,"role":"owner","name":null}),
                            );
                        }
                        self.available =
                            data["available"].as_bool().unwrap_or(true) || !rows.is_empty();
                    }
                    None => {
                        self.error = Some("Could not read the workspace list.".into());
                        cx.notify();
                        return;
                    }
                }
                self.workspaces_loaded = true;
                if self.selected_org().is_some() {
                    self.send(Kind::Team, methods::CLOUD_WORKSPACE_TEAM, json!({}), cx);
                }
            }
            Kind::Team => {
                if data["role"].is_string() {
                    self.data = data.clone();
                } else {
                    self.error = Some("Could not read workspace settings.".into());
                }
            }
            Kind::Preview => {
                if let Some((mut question, mut body)) = self.member_preview.take() {
                    let preview = &data["preview"];
                    if !preview["seatBilling"].is_boolean() {
                        self.error = Some(
                            "Could not verify the billing effect. Refresh and try again.".into(),
                        );
                    } else {
                        if preview["seatBilling"] == true {
                            question.push_str(&format!(
                                " Projected billable members: {}.",
                                preview["billableMembers"].as_u64().unwrap_or(0)
                            ));
                            if let Some(cents) = preview["amountDueCents"].as_i64() {
                                question.push_str(&format!(
                                    " Projected invoice amount: ${:.2} {}.",
                                    cents as f64 / 100.,
                                    preview["currency"].as_str().unwrap_or("usd").to_uppercase()
                                ));
                            }
                            let agreement = &preview["agreement"];
                            if let (Some(base), Some(seat), Some(count)) = (
                                agreement["priceMicros"].as_i64(),
                                agreement["seatPriceMicros"].as_i64(),
                                preview["billableMembers"].as_i64(),
                            ) {
                                question.push_str(&format!(
                                    " Recurring total: ${:.2}/{}.",
                                    (base as f64 + seat as f64 * count as f64) / 1_000_000.,
                                    agreement["interval"].as_str().unwrap_or("month")
                                ));
                            }
                        } else {
                            question.push_str(" This agreement has no seat charge.");
                        }
                        if let Some(fingerprint) = data["previewFingerprint"].as_str() {
                            body["expectedPreview"] = json!(fingerprint);
                        }
                        self.confirmation =
                            Some((question, methods::CLOUD_WORKSPACE_MEMBER_UPDATE, body));
                    }
                }
            }
            Kind::Mutation => {
                // Invitations and revocations confirm without a review step;
                // retire the sent address so the field is ready for the next one.
                let left_workspace = self.confirming_departure();
                if self.confirmation.take().is_none() {
                    self.email
                        .update(cx, |input, cx| input.set_value(String::new(), cx));
                }
                if left_workspace {
                    self.data = Value::Null;
                    self.request_list(cx);
                } else {
                    self.send(Kind::Team, methods::CLOUD_WORKSPACE_TEAM, json!({}), cx);
                }
            }
            Kind::Create | Kind::AcceptInvitation => {
                if kind == Kind::Create {
                    self.create_intent = None;
                } else {
                    self.forget_invitation(&data["invitationId"]);
                }
                self.create_open = false;
                let workspace = &data["workspace"];
                if let Some(id) = workspace["id"].as_str() {
                    if !self.workspaces.iter().any(|row| row["id"] == id) {
                        self.workspaces.push(workspace.clone());
                    }
                    self.select_workspace(id.to_owned(), cx);
                    if kind == Kind::Create {
                        // A new workspace starts in its setup: GitHub, then a plan.
                        cx.emit(Request {
                            id: 0,
                            method: OPEN_SETUP,
                            params: Value::Null,
                        });
                    }
                } else {
                    self.error = Some("Refresh your workspaces and select the team.".into());
                }
            }
            Kind::DeclineInvitation => self.forget_invitation(&data["invitationId"]),
            Kind::Admin(method) => {
                self.admin_intents.remove(method);
                self.administration.insert(method, data.clone());
                let data = data.clone();
                self.defaults_reply(method, &data);
                let data = &data;
                if method == methods::CLOUD_CONTEXT {
                    self.admin_request(methods::CLOUD_WORKSPACE_AUTOMATIONS, json!({}), cx);
                }
                if method == methods::CLOUD_WORKSPACE_AUTOMATION_SAVE {
                    if let Some(revision) = data["revision"].as_i64() {
                        self.automation.revision = revision;
                    }
                    self.admin_request(methods::CLOUD_WORKSPACE_AUTOMATIONS, json!({}), cx);
                }
                if method == methods::CLOUD_WORKSPACE_NAME_UPDATE {
                    self.request_list(cx);
                }
                if method == methods::CLOUD_WORKSPACE_DELETION_REQUEST
                    && !data["preview"].is_object()
                {
                    self.confirmation = None;
                    self.send(
                        Kind::Admin(methods::CLOUD_WORKSPACE_DELETION),
                        methods::CLOUD_WORKSPACE_DELETION,
                        json!({}),
                        cx,
                    );
                }
                if method == methods::CLOUD_WORKSPACE_DELETION_REQUEST
                    && data["preview"].is_object()
                {
                    if let Some(org) = self.owner.as_ref().and_then(|(_, org)| org.clone()) {
                        self.confirmation = Some((
                            format!(
                                "Delete this workspace? {} retained resources will be cleaned up. Billing history and outstanding liabilities remain.",
                                data["preview"]["retainedResources"]
                            ),
                            methods::CLOUD_WORKSPACE_DELETION_REQUEST,
                            json!({"idempotencyKey":format!("workspace-delete:{}",uuid::Uuid::new_v4()),"reason":"Requested from workspace settings","confirmWorkspaceId":org}),
                        ));
                    }
                }
            }
            Kind::Select => {
                self.request_list(cx);
            }
        }
        cx.notify();
    }
    fn preview_member(&mut self, question: String, body: Value, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        self.confirmation = None;
        self.member_preview = Some((question, body.clone()));
        let mut request = body;
        request["previewOnly"] = json!(true);
        self.send(
            Kind::Preview,
            methods::CLOUD_WORKSPACE_MEMBER_UPDATE,
            request,
            cx,
        );
    }
    fn confirming_departure(&self) -> bool {
        self.confirmation.as_ref().is_some_and(|(_, method, body)| {
            *method == methods::CLOUD_WORKSPACE_MEMBER_UPDATE
                && body.get("role").is_some_and(Value::is_null)
                && body["membershipId"].is_string()
                && body["membershipId"] == self.data["membershipId"]
        })
    }
    fn mutate(&mut self, method: &'static str, params: Value, cx: &mut Context<Self>) {
        if method == methods::CLOUD_WORKSPACE_DELETION_REQUEST {
            self.admin_request(method, params, cx);
            return;
        }
        self.send(Kind::Mutation, method, params, cx);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::prelude::v1::test;
    #[gpui::test]
    fn member_confirmation_requires_the_returned_billing_preview(cx: &mut TestAppContext) {
        cx.update(crate::initialize);
        let window = cx.add_window(|window, cx| TeamCard::new(window, cx));
        window.update(cx, |card, _, cx| {
            card.owner = Some(("alice".into(), Some("team".into())));
            card.preview_member("Promote this member?".into(), json!({"membershipId":"target","role":"admin"}), cx);
            assert!(card.confirmation.is_none());
            let request = card.pending.unwrap().0;
            card.receive(request, Ok(json!({"accountId":"alice","organizationId":"team","data":{
                "previewFingerprint":"reviewed-price-and-roster",
                "preview":{"seatBilling":true,"billableMembers":3,"amountDueCents":1234,"currency":"usd",
                    "agreement":{"priceMicros":30000000,"seatPriceMicros":5000000,"interval":"month"}}
            }})), cx);
            let (question, method, body) = card.confirmation.as_ref().unwrap();
            assert_eq!(*method, methods::CLOUD_WORKSPACE_MEMBER_UPDATE);
            assert!(question.contains("$12.34 USD"));
            assert!(question.contains("$45.00/month"));
            assert_eq!(body["expectedPreview"], "reviewed-price-and-roster");
            assert!(body.get("previewOnly").is_none());
            card.set_owner(Some(("alice".into(), Some("different".into()))), cx);
            assert!(card.confirmation.is_none());
            assert!(card.member_preview.is_none());
        }).unwrap();
    }
    #[gpui::test]
    fn empty_workspace_list_waits_for_the_person_to_create_or_join(cx: &mut TestAppContext) {
        cx.update(crate::initialize);
        let window = cx.add_window(|window, cx| TeamCard::new(window, cx));
        window
            .update(cx, |card, _, cx| {
                card.set_owner(Some(("alice".into(), None)), cx);
                let request = card.pending.unwrap().0;
                card.receive(
                    request,
                    Ok(json!({"accountId":"alice","organizationId":null,
                "data":{"workspaces":[]}})),
                    cx,
                );
                assert!(card.workspaces_loaded);
                assert!(card.pending.is_none());
                assert!(card.needs_team());
            })
            .unwrap();
    }
    #[gpui::test]
    fn one_list_holds_every_workspace_and_personal_is_selected_by_id(cx: &mut TestAppContext) {
        cx.update(crate::initialize);
        let window = cx.add_window(|window, cx| TeamCard::new(window, cx));
        let key = |name: &str| KeyDownEvent {
            keystroke: gpui::Keystroke::parse(name).unwrap(),
            is_held: false,
            prefer_character_input: false,
        };
        window
            .update(cx, |card, _, cx| {
                card.set_account_name(Some("Ada Lovelace".into()), cx);
                card.set_owner(Some(("alice".into(), Some("team-1".into()))), cx);
                let (list, _) = card.pending.unwrap();
                card.receive(
                    list,
                    Ok(json!({"accountId":"alice","organizationId":"team-1",
                "data":{"workspaces":[
                    {"id":"personal","legacy":true,"role":"owner","name":null},
                    {"id":"team-1","name":"One"},{"id":"team-2","name":"Two"}]}})),
                    cx,
                );
                card.pending = None;
                assert_eq!(card.workspace_name(&card.workspaces[0]), "Ada Lovelace");

                // The selected team is row 1 of one list; personal is row 0.
                card.toggle_switcher(cx);
                assert_eq!(card.switcher_index, 1);
                card.switcher_key(&key("up"), cx);
                assert_eq!(card.switcher_index, 0);
                card.switcher_key(&key("up"), cx);
                assert_eq!(
                    card.switcher_index, 2,
                    "up from the first row wraps to the last"
                );
                card.switcher_key(&key("home"), cx);
                card.switcher_key(&key("enter"), cx);
                let (_, kind) = card.pending.unwrap();
                assert!(kind == Kind::Select);

                // While that request is in flight, another selection waits.
                assert!(!card.select_workspace("team-2".into(), cx));
            })
            .unwrap();
    }
    #[gpui::test]
    fn a_server_without_the_personal_row_still_lists_it_first(cx: &mut TestAppContext) {
        cx.update(crate::initialize);
        let window = cx.add_window(|window, cx| TeamCard::new(window, cx));
        window
            .update(cx, |card, _, cx| {
                card.set_owner(Some(("alice".into(), None)), cx);
                let (list, _) = card.pending.unwrap();
                card.receive(
                    list,
                    Ok(json!({"accountId":"alice","organizationId":null,
                "data":{"workspaces":[{"id":"team-1","name":"One"}]}})),
                    cx,
                );
                assert_eq!(card.workspaces[0]["id"], "personal");
                assert_eq!(card.selected_id(), Some("personal"));
                assert_eq!(card.current_name(), "Personal");
                assert!(!card.needs_team());
            })
            .unwrap();
    }
    #[gpui::test]
    fn workspaces_turned_off_on_the_server_hide_creation_instead_of_erroring(
        cx: &mut TestAppContext,
    ) {
        cx.update(crate::initialize);
        let window = cx.add_window(|window, cx| TeamCard::new(window, cx));
        window
            .update(cx, |card, _, cx| {
                card.set_owner(Some(("alice".into(), None)), cx);
                let list = card.pending.unwrap().0;
                card.receive(
                    list,
                    Ok(json!({"accountId":"alice","organizationId":null,
                "data":{"workspaces":[],"available":false}})),
                    cx,
                );
                assert!(!card.available && card.needs_team() && card.error.is_none());

                card.available = true;
                card.create_open = true;
                card.send(Kind::Create, methods::CLOUD_WORKSPACE_CREATE, json!({}), cx);
                let create = card.pending.unwrap().0;
                card.receive(
                    create,
                    Err(zuse_protocol::workspace_account::WORKSPACES_UNAVAILABLE.into()),
                    cx,
                );
                assert!(!card.available && !card.create_open && card.error.is_none());
            })
            .unwrap();
    }
    #[gpui::test]
    fn verified_handoff_retries_failed_workspace_list_without_losing_drafts_or_accepting_old_replies(
        cx: &mut TestAppContext,
    ) {
        cx.update(crate::initialize);
        let window = cx.add_window(|window, cx| TeamCard::new(window, cx));
        let owner = Some(("alice".into(), Some("team".into())));
        let first = window
            .update(cx, |card, _, cx| {
                // Begin with an already-mounted owner, as after the first
                // verified identity receipt; no owner-change render is under test.
                card.owner = owner.clone();
                card.send(Kind::List, methods::CLOUD_WORKSPACE_LIST, json!({}), cx);
                card.pending.unwrap().0
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |card, _, cx| {
                card.name.update(cx, |input, cx| {
                    input.set_value("Unsent workspace name".into(), cx)
                });
                card.email.update(cx, |input, cx| {
                    input.set_value("teammate@example.test".into(), cx)
                });
            })
            .unwrap();
        cx.run_until_parked();
        window.update(cx,|card,_,cx|{
            assert_eq!(card.name.read(cx).value(cx),"Unsent workspace name");assert_eq!(card.email.read(cx).value(cx),"teammate@example.test");
            card.receive(first,Err("transport verification pending".into()),cx);
            assert!(card.pending.is_none());assert!(card.error.is_some());
            card.reconnect_owner(owner,cx);let current=card.pending.unwrap().0;assert_ne!(first,current);assert!(card.error.is_none());
            assert_eq!(card.name.read(cx).value(cx),"Unsent workspace name");assert_eq!(card.email.read(cx).value(cx),"teammate@example.test");
            card.receive(first,Ok(json!({"accountId":"alice","organizationId":"team","data":{"workspaces":[{"id":"team","name":"Old private name"}]}})),cx);
            assert_eq!(card.pending.unwrap().0,current);assert!(card.workspaces.is_empty());
            card.receive(first,Err("late old transport error".into()),cx);assert_eq!(card.pending.unwrap().0,current);assert!(card.error.is_none());
            card.receive(current,Ok(json!({"accountId":"alice","organizationId":"team","data":{"workspaces":[{"id":"team","name":"Current workspace"}]}})),cx);
            assert_eq!(card.current_name(),"Current workspace");assert!(card.pending.is_some_and(|(_,kind)|kind==Kind::Team));
        }).unwrap();
        cx.run_until_parked();
    }

    #[gpui::test]
    fn retired_workspace_replies_cannot_populate_or_clear_the_new_request(cx: &mut TestAppContext) {
        cx.update(crate::initialize);
        let window = cx.add_window(|window, cx| TeamCard::new(window, cx));
        window.update(cx,|card,_,cx|{
            card.set_owner(Some(("alice".into(),Some("one".into()))),cx);
            let first=card.pending.unwrap().0;
            card.set_owner(Some(("alice".into(),Some("two".into()))),cx);
            let current=card.pending.unwrap().0;
            assert_ne!(first,current);
            card.receive(first,Ok(json!({"accountId":"alice","organizationId":"one","data":{"workspaces":[{"id":"one","name":"Old"}]}})),cx);
            assert_eq!(card.pending.unwrap().0,current);
            assert!(card.workspaces.is_empty());
            card.receive(current,Ok(json!({"accountId":"alice","organizationId":"two","data":{"workspaces":[{"id":"two","name":"Current"}]}})),cx);
            let team=card.pending.unwrap().0;
            card.receive(team,Ok(json!({"accountId":"alice","organizationId":"two","data":{"role":"billing","members":[],"invitations":[],"resources":[]}})),cx);
            assert_eq!(card.data["role"],"billing");
            assert!(card.pending.is_none());
            card.set_owner(Some(("bob".into(),Some("two".into()))),cx);
            assert!(card.data.is_null());
            assert!(card.workspaces.is_empty());
        }).unwrap();
    }
}
