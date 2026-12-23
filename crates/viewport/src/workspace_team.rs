//! Shared native/browser workspace settings. Hosts transport requests; replies are scope fenced.
//!
//! One card drives every workspace surface: the sidebar switcher, the
//! Workspace settings page, its dialogs (create, invite, confirm) and the
//! workspace steps of onboarding. The pieces live in submodules:
//! [`incoming`] (invitations to me), [`invite`] (inviting people),
//! [`view`] (the settings page), [`switcher`] and [`dialogs`].
use crate::input::TextInput;
use crate::settings_style as s;
use gpui::{prelude::*, *};
use serde_json::{Value, json};
use zuse_protocol::methods;
mod admin;
mod budgets;
mod defaults;
mod dialogs;
mod fixture;
mod incoming;
mod invite;
mod style;
mod switcher;
mod view;
pub use incoming::Invitation;
pub use invite::InviteStatus;
/// Monogram avatar shared with the chat Share popover.
pub(crate) use style::avatar;
pub use switcher::AccountMenu;

/// Marks a request the Budgets section sent, whose replies go back to it.
const BUDGET_REQUEST: u64 = 1 << 62;

/// Local host navigation, never forwarded to the engine or account API.
pub const OPEN_SETTINGS: &str = "ui.workspace.settings";
/// Local host navigation to where model connections are added (Cloud → Agents).
/// `params.scope` is `"personal"` or `"workspace"`; never forwarded.
pub const OPEN_CONNECTIONS: &str = "ui.workspace.connections";
/// Local host navigation to the new workspace's setup: onboarding from
/// "Invite your team", shown right after creating one from the switcher or
/// the settings page. Never forwarded.
pub const OPEN_SETUP: &str = "ui.workspace.setup";
/// The onboarding step [`OPEN_SETUP`] opens at.
pub const SETUP_STEP: &str = "invite";
pub struct Request {
    pub id: u64,
    pub method: &'static str,
    pub params: Value,
}
#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    List,
    Team,
    Mutation,
    Preview,
    Create,
    Invite,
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

/// A change that waits for the person to confirm it in a dialog: removing
/// or promoting a member (after the server's billing preview), leaving,
/// deleting the workspace, or cleaning up a cloud computer.
#[derive(Clone, Debug)]
pub(super) struct Confirmation {
    pub(super) title: String,
    pub(super) message: String,
    /// What the change costs, from the server's billing preview.
    pub(super) details: Vec<String>,
    /// The confirm button's label ("Remove member").
    pub(super) action: String,
    pub(super) destructive: bool,
    /// Text typed before a destructive action unlocks (the workspace name).
    pub(super) type_to_confirm: Option<String>,
    /// Said once the server accepts the change.
    pub(super) success: String,
    pub(super) method: &'static str,
    pub(super) body: Value,
    /// Preview is still loading while the dialog is already open.
    pub(super) loading: bool,
}

/// Shown on the settings page right after creating or joining a workspace.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Welcome {
    pub(super) workspace: String,
    pub(super) name: String,
    pub(super) joined: bool,
    pub(super) role: String,
    pub(super) inviter: Option<String>,
}

/// Where an open dialog is drawn: the settings page when it was opened
/// there, otherwise beside the sidebar switcher. Each is mounted alone in
/// some hosts, so a dialog follows the surface that opened it.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub(super) enum Surface {
    #[default]
    Switcher,
    Page,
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
    /// A short confirmation of the last change ("Invitation cancelled.").
    flash: Option<(u64, String)>,
    pending: Option<(u64, Kind)>,
    sequence: u64,
    email: Entity<TextInput>,
    name: Entity<TextInput>,
    _input_events: Vec<Subscription>,
    confirmation: Option<Confirmation>,
    member_preview: Option<Confirmation>,
    /// The typed confirmation for deleting the workspace.
    confirm_input: Entity<TextInput>,
    /// Focus for an open confirmation, so Escape and Enter reach it.
    dialog_focus: FocusHandle,
    /// The open confirmation has taken focus once.
    confirm_focused: bool,
    create_intent: Option<(String, String)>,
    /// The create or join request onboarding sent, which continues on its
    /// own instead of asking the host to open setup.
    quiet_request: Option<u64>,
    /// A workspace just created from the switcher: its setup opens once the
    /// host has switched to it, so invitations never reach the old one.
    setup_after_switch: Option<String>,
    /// What a pending revoke or resend says once it lands.
    pending_success: Option<String>,
    reset_inputs: bool,
    switcher_open: bool,
    dialog_surface: Surface,
    menu: Option<String>,
    switcher_index: usize,
    /// The host's shortcut for each switcher row, first row first.
    shortcuts: Vec<String>,
    switcher_focus: FocusHandle,
    administration: std::collections::BTreeMap<&'static str, Value>,
    admin_intents: std::collections::BTreeMap<&'static str, (Value, String)>,
    rename: Entity<TextInput>,
    /// The name the rename field was last filled with, so a refresh never
    /// overwrites what is being typed.
    rename_seed: Option<String>,
    invite: invite::Draft,
    welcome: Option<Welcome>,
    last_focus_refresh: Option<std::time::Instant>,
    budgets: Entity<budgets::BudgetCard>,
    /// The page is showing the budgets, so a refresh reads them too.
    budgets_shown: bool,
}
impl EventEmitter<Request> for TeamCard {}
impl TeamCard {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(30))
                    .await;
                if this
                    .update(cx, |this, cx| {
                        if this.selected_org().is_some() && this.pending.is_none() {
                            this.send(Kind::Team, methods::CLOUD_WORKSPACE_TEAM, json!({}), cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let (name, email, mut events) = Self::inputs(window, cx);
        let rename = cx.new(|cx| TextInput::new("Workspace name", window, cx));
        let confirm_input = cx.new(|cx| TextInput::new("Workspace name", window, cx));
        events.push(cx.observe(&rename, |_, _, cx| cx.notify()));
        events.push(cx.observe(&confirm_input, |_, _, cx| cx.notify()));
        let budgets = cx.new(|cx| budgets::BudgetCard::new(window, cx));
        cx.subscribe(&budgets, |_, _, request: &Request, cx| {
            cx.emit(Request {
                id: BUDGET_REQUEST | request.id,
                method: request.method,
                params: request.params.clone(),
            })
        })
        .detach();
        Self {
            owner: None,
            account_name: None,
            workspaces: vec![],
            workspaces_loaded: false,
            incoming: Default::default(),
            create_open: false,
            available: true,
            data: Value::Null,
            error: None,
            flash: None,
            pending: None,
            sequence: 0,
            email,
            name,
            _input_events: events,
            confirmation: None,
            member_preview: None,
            confirm_input,
            dialog_focus: cx.focus_handle(),
            confirm_focused: false,
            create_intent: None,
            quiet_request: None,
            setup_after_switch: None,
            pending_success: None,
            reset_inputs: false,
            switcher_open: false,
            dialog_surface: Surface::Switcher,
            menu: None,
            switcher_index: 0,
            shortcuts: vec![],
            switcher_focus: cx.focus_handle(),
            administration: Default::default(),
            admin_intents: Default::default(),
            rename,
            rename_seed: None,
            invite: Default::default(),
            welcome: None,
            last_focus_refresh: None,
            budgets,
            budgets_shown: false,
        }
    }
    /// The workspace name and invite fields with their Enter and edit handlers.
    fn inputs(
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<TextInput>, Entity<TextInput>, Vec<Subscription>) {
        let (name, name_submit) = Self::name_input(window, cx);
        let (email, mut events) = Self::email_input(window, cx);
        events.push(name_submit);
        events.push(cx.observe(&name, |_, _, cx| cx.notify()));
        (name, email, events)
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
    /// The host's shortcut for each switcher row, first row first.
    pub fn set_shortcuts(&mut self, shortcuts: Vec<String>, cx: &mut Context<Self>) {
        if self.shortcuts != shortcuts {
            self.shortcuts = shortcuts;
            cx.notify();
        }
    }
    pub fn set_owner(&mut self, owner: Option<(String, Option<String>)>, cx: &mut Context<Self>) {
        if self.owner == owner {
            return;
        }
        // A welcome follows the person into the workspace they just made or joined.
        let welcome = self.welcome.take().filter(|welcome| {
            owner
                .as_ref()
                .and_then(|(_, org)| org.as_deref())
                .is_some_and(|org| org == welcome.workspace)
                && self.owner.as_ref().map(|(account, _)| account)
                    == owner.as_ref().map(|(account, _)| account)
        });
        // Setup opens only in the workspace that was just created.
        let setup = self.setup_after_switch.take().filter(|id| {
            owner
                .as_ref()
                .and_then(|(_, org)| org.as_deref())
                .is_some_and(|org| org == id)
                && self.owner.as_ref().map(|(account, _)| account)
                    == owner.as_ref().map(|(account, _)| account)
        });
        let same_account = self.owner.as_ref().map(|(account, _)| account)
            == owner.as_ref().map(|(account, _)| account);
        self.owner = owner;
        self.budgets.update(cx, |budgets, cx| budgets.clear(cx));
        self.budgets_shown = false;
        self.quiet_request = None;
        self.switcher_open = false;
        self.menu = None;
        self.administration.clear();
        self.admin_intents.clear();
        // Its workspaces and invitations are the account's: a switch keeps
        // them on screen while they refresh.
        if same_account {
            self.incoming.request = None;
            self.incoming.responding = None;
        } else {
            self.workspaces.clear();
            self.workspaces_loaded = false;
            self.incoming = Default::default();
            self.available = true;
        }
        self.create_open = false;
        self.data = Value::Null;
        self.pending = None;
        self.error = None;
        self.flash = None;
        self.confirmation = None;
        self.member_preview = None;
        self.create_intent = None;
        self.pending_success = None;
        self.rename_seed = None;
        self.invite = Default::default();
        self.welcome = welcome;
        // Drafts can include another account's email address. Retire them on identity changes.
        self.reset_inputs = true;
        self.email
            .update(cx, |input, cx| input.set_value(String::new(), cx));
        self.refresh_workspace_settings(cx);
        if setup.is_some() {
            cx.emit(Request {
                id: 0,
                method: OPEN_SETUP,
                params: Value::Null,
            });
        }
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
        self.quiet_request = None;
        self.incoming.request = None;
        self.error = None;
        if self
            .confirmation
            .as_ref()
            .is_some_and(|confirmation| confirmation.loading)
        {
            self.confirmation = None;
        }
        self.invite.interrupt();
        self.refresh_workspace_settings(cx);
    }
    pub fn refresh_workspace_settings(&mut self, cx: &mut Context<Self>) {
        self.last_focus_refresh = Some(std::time::Instant::now());
        self.request_list(cx);
        self.refresh_invitations(cx);
        if self.budgets_shown {
            self.budgets.update(cx, |budgets, cx| budgets.refresh(cx));
        }
    }
    /// The Budgets section, read once it is on screen.
    fn budgets_section(&mut self, cx: &mut Context<Self>) -> Entity<budgets::BudgetCard> {
        let members = self.members();
        let first = !std::mem::replace(&mut self.budgets_shown, true);
        self.budgets.update(cx, |budgets, cx| {
            budgets.members = members;
            if first {
                budgets.refresh(cx);
            }
        });
        self.budgets.clone()
    }
    /// Throttled refresh when the desktop window regains focus so external
    /// org/workspace membership changes appear without restarting the app.
    pub fn refresh_on_focus(&mut self, cx: &mut Context<Self>) {
        if self.owner.is_none() || self.pending.is_some() {
            return;
        }
        const COOLDOWN: std::time::Duration = std::time::Duration::from_secs(20);
        if self
            .last_focus_refresh
            .is_some_and(|at| at.elapsed() < COOLDOWN)
        {
            return;
        }
        self.refresh_workspace_settings(cx);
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
            self.request_list(cx);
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
    /// Returns false while a change to the workspace is still in flight.
    pub fn select_workspace(&mut self, id: String, cx: &mut Context<Self>) -> bool {
        // A choice replaces a read in flight, or an earlier choice: the last
        // one wins (a late reply no longer matches).
        if matches!(
            self.pending,
            Some((_, Kind::List | Kind::Team | Kind::Select))
        ) {
            self.pending = None;
        }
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
    /// Every listed workspace, in the switcher's order: its id and name.
    pub fn choices(&self) -> Vec<(String, String)> {
        self.workspaces
            .iter()
            .filter_map(|row| Some((row["id"].as_str()?.to_owned(), self.workspace_name(row))))
            .collect()
    }
    /// Select the switcher's row `slot` (from 0). Nothing there: no change.
    pub fn select_slot(&mut self, slot: usize, cx: &mut Context<Self>) {
        if let Some((id, _)) = self.choices().into_iter().nth(slot) {
            self.select_workspace(id, cx);
        }
    }
    /// Select the workspace after (or before) this one, around the ends.
    pub fn step_workspace(&mut self, forward: bool, cx: &mut Context<Self>) {
        let choices = self.choices();
        let Some(at) = choices
            .iter()
            .position(|(id, _)| Some(id.as_str()) == self.selected_id())
        else {
            return;
        };
        let step = if forward { 1 } else { choices.len() - 1 };
        let next = (at + step) % choices.len();
        self.select_workspace(choices[next].0.clone(), cx);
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
    /// The person's role in the selected workspace: the server's answer, or
    /// the workspace list's until it arrives.
    pub(super) fn role(&self) -> Option<&str> {
        self.data["role"].as_str().or_else(|| {
            let selected = self.selected_org()?;
            self.workspaces.iter().find(|row| row["id"] == selected)?["role"].as_str()
        })
    }
    /// Whether this person may invite people into the selected workspace:
    /// `None` until its role is known.
    pub fn can_invite(&self) -> Option<bool> {
        if !self.available || self.in_legacy_personal() {
            return Some(false);
        }
        self.selected_org()?;
        self.role().map(|role| matches!(role, "owner" | "admin"))
    }
    /// Whether this person may choose the workspace's plan (owners, admins
    /// and billing members): `None` until its role is known.
    pub fn can_pay(&self) -> Option<bool> {
        if !self.available || self.in_legacy_personal() {
            return Some(true);
        }
        self.selected_org()?;
        self.role().map(|role| {
            zuse_protocol::workspace_account::WorkspaceRole::parse(role)
                .is_some_and(|role| role.can_bill())
        })
    }
    pub fn billing_required(&self) -> bool {
        self.selected_org().is_some() && self.data["billingRequired"] == true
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
            .or_else(|| {
                self.welcome
                    .as_ref()
                    .filter(|welcome| welcome.workspace == selected)
                    .map(|welcome| welcome.name.clone())
            })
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
    /// Shows `text` as a quiet success line for a few seconds.
    fn flash(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.sequence = self.sequence.wrapping_add(1);
        let id = self.sequence;
        self.flash = Some((id, text.into()));
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(5))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.flash.as_ref().is_some_and(|(shown, _)| *shown == id) {
                    this.flash = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
    pub fn receive(&mut self, id: u64, result: Result<Value, String>, cx: &mut Context<Self>) {
        if id & BUDGET_REQUEST != 0 {
            self.budgets.update(cx, |budgets, cx| {
                budgets.receive(id & !BUDGET_REQUEST, result, cx)
            });
            return;
        }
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
                if kind == Kind::Invite {
                    // Keep what already went out; the rest waits as chips.
                    self.invite.landed(Err(
                        "Workspaces aren't available right now. Try again later.".into(),
                    ));
                    self.invite.interrupt();
                }
                cx.notify();
                return;
            }
            Err(error) => {
                self.receive_error(kind, error, cx);
                cx.notify();
                return;
            }
        };
        if kind != Kind::Select {
            let Some((account, org)) = &self.owner else {
                return;
            };
            if value["accountId"] != *account || value["organizationId"] != json!(org) {
                self.error = Some("Your workspace changed. Refresh to continue.".into());
                if kind == Kind::Invite {
                    self.invite.interrupt();
                }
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
                        // The server lists the legacy personal workspace
                        // only while the account still has data in it.
                        self.workspaces = rows.clone();
                        self.available =
                            data["available"].as_bool().unwrap_or(true) || !rows.is_empty();
                    }
                    None => {
                        self.error = Some("Couldn't read your workspaces.".into());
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
                    self.error = Some("Couldn't read this workspace's settings.".into());
                }
            }
            Kind::Preview => {
                if let Some(mut confirmation) = self.member_preview.take() {
                    let preview = &data["preview"];
                    if !preview["seatBilling"].is_boolean() {
                        self.error = Some(
                            "Couldn't check what this change costs. Refresh and try again.".into(),
                        );
                    } else {
                        confirmation.details = billing_details(preview);
                        if let Some(fingerprint) = data["previewFingerprint"].as_str() {
                            confirmation.body["expectedPreview"] = json!(fingerprint);
                        }
                        self.confirmation = Some(confirmation);
                    }
                }
            }
            Kind::Mutation => {
                let left_workspace = self.confirming_departure();
                let success = self
                    .confirmation
                    .take()
                    .map(|confirmation| confirmation.success)
                    .or(self.pending_success.take());
                if let Some(success) = success {
                    self.flash(success, cx);
                }
                if left_workspace {
                    self.data = Value::Null;
                    self.welcome = None;
                    self.request_list(cx);
                } else {
                    self.send(Kind::Team, methods::CLOUD_WORKSPACE_TEAM, json!({}), cx);
                }
            }
            Kind::Invite => {
                let duplicate = data["duplicate"] == true;
                self.invite.landed(Ok(duplicate));
                self.send_next_invitation(cx);
            }
            Kind::Create | Kind::AcceptInvitation => {
                let joined = kind == Kind::AcceptInvitation;
                self.incoming.responding = None;
                let inviter = if joined {
                    let inviter = self.inviter_of(&data["invitationId"]);
                    self.forget_invitation(&data["invitationId"]);
                    inviter
                } else {
                    self.create_intent = None;
                    None
                };
                self.create_open = false;
                let workspace = &data["workspace"];
                if let Some(id) = workspace["id"].as_str() {
                    if !self.workspaces.iter().any(|row| row["id"] == id) {
                        self.workspaces.push(workspace.clone());
                    }
                    self.welcome = Some(Welcome {
                        workspace: id.to_owned(),
                        name: workspace["name"].as_str().unwrap_or("Workspace").to_owned(),
                        joined,
                        role: workspace["role"]
                            .as_str()
                            .unwrap_or(if joined { "member" } else { "owner" })
                            .to_owned(),
                        inviter,
                    });
                    let quiet = self.quiet_request.take() == Some(expected);
                    let here = self.selected_id() == Some(id);
                    self.select_workspace(id.to_owned(), cx);
                    if quiet {
                        // Onboarding continues on its own.
                    } else if joined {
                        // A joined workspace opens on its welcome.
                        cx.emit(Request {
                            id: 0,
                            method: OPEN_SETTINGS,
                            params: Value::Null,
                        });
                    } else if here {
                        cx.emit(Request {
                            id: 0,
                            method: OPEN_SETUP,
                            params: Value::Null,
                        });
                    } else {
                        // A new workspace starts in its setup, at "Invite
                        // your team", once the switch to it lands.
                        self.setup_after_switch = Some(id.to_owned());
                    }
                } else {
                    self.quiet_request = None;
                    self.error = Some("Refresh your workspaces and select the new one.".into());
                }
            }
            Kind::DeclineInvitation => {
                let name = self
                    .incoming
                    .rows
                    .iter()
                    .find(|row| row["id"] == data["invitationId"])
                    .and_then(|row| row["workspaceName"].as_str())
                    .map(str::to_owned);
                self.forget_invitation(&data["invitationId"]);
                self.flash(
                    match name {
                        Some(name) => format!("Declined the invitation to {name}."),
                        None => "Invitation declined.".into(),
                    },
                    cx,
                );
            }
            Kind::Admin(method) => {
                self.admin_intents.remove(method);
                self.administration.insert(method, data.clone());
                let data = data.clone();
                self.defaults_reply(method, &data);
                let data = &data;
                if method == methods::CLOUD_WORKSPACE_NAME_UPDATE {
                    self.rename_seed = None;
                    self.flash("Workspace renamed.", cx);
                    self.request_list(cx);
                }
                if method == methods::CLOUD_WORKSPACE_DELETION_REQUEST
                    && !data["preview"].is_object()
                {
                    let name = self.current_name();
                    let deleted_org = self.selected_org().map(str::to_owned);
                    self.confirmation = None;
                    self.flash(format!("{name} is being deleted."), cx);
                    if let Some(org) = deleted_org {
                        self.leave_deleted_workspace(&org, cx);
                    }
                }
                if method == methods::CLOUD_WORKSPACE_DELETION_REQUEST
                    && data["preview"].is_object()
                {
                    let preview = &data["preview"];
                    if preview["alreadyRequested"] == true {
                        let name = self.current_name();
                        let deleted_org = self.selected_org().map(str::to_owned);
                        self.confirmation = None;
                        self.flash(format!("{name} is already being deleted."), cx);
                        if let Some(org) = deleted_org {
                            self.leave_deleted_workspace(&org, cx);
                        }
                    } else if let Some(confirmation) = self.confirmation.as_mut()
                        && confirmation.method == methods::CLOUD_WORKSPACE_DELETION_REQUEST
                    {
                        confirmation.message = deletion_message(Some(preview));
                        confirmation.loading = false;
                    }
                }
            }
            Kind::Select => {
                self.request_list(cx);
            }
        }
        cx.notify();
    }
    /// A request failed: say why in words, and keep what was being done.
    fn receive_error(&mut self, kind: Kind, error: String, cx: &mut Context<Self>) {
        match kind {
            Kind::Create => self.quiet_request = None,
            Kind::Select => self.setup_after_switch = None,
            Kind::Preview => {
                self.member_preview = None;
                self.confirmation = None;
            }
            Kind::Invite => {
                self.invite.landed(Err(friendly(&error)));
                self.send_next_invitation(cx);
                return;
            }
            Kind::AcceptInvitation | Kind::DeclineInvitation => {
                self.quiet_request = None;
                self.error = Some(self.response_error(kind, &error));
                return;
            }
            Kind::Mutation => {
                self.pending_success = None;
                if error.to_lowercase().contains("billing preview changed") {
                    if let Some(mut confirmation) = self.confirmation.take() {
                        if confirmation.method == methods::CLOUD_WORKSPACE_MEMBER_UPDATE {
                            if let Some(object) = confirmation.body.as_object_mut() {
                                object.remove("expectedPreview");
                            }
                            confirmation.details.clear();
                            self.preview_member(confirmation, cx);
                            self.error = Some(
                                "The price changed. Review the new terms before confirming.".into(),
                            );
                            return;
                        }
                    }
                }
            }
            Kind::Admin(methods::CLOUD_WORKSPACE_DELETION_REQUEST) => {
                if let Some(confirmation) = self.confirmation.as_mut()
                    && confirmation.method == methods::CLOUD_WORKSPACE_DELETION_REQUEST
                    && confirmation.loading
                {
                    confirmation.loading = false;
                }
            }
            _ => {}
        }
        self.error = Some(friendly(&error));
    }
    /// Asks the server what a member change costs, then confirms it in a dialog.
    fn preview_member(&mut self, confirmation: Confirmation, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        self.confirmation = None;
        let mut request = confirmation.body.clone();
        request["previewOnly"] = json!(true);
        self.member_preview = Some(confirmation);
        self.send(
            Kind::Preview,
            methods::CLOUD_WORKSPACE_MEMBER_UPDATE,
            request,
            cx,
        );
    }
    fn confirming_departure(&self) -> bool {
        self.confirmation.as_ref().is_some_and(|confirmation| {
            confirmation.method == methods::CLOUD_WORKSPACE_MEMBER_UPDATE
                && confirmation.body.get("role").is_some_and(Value::is_null)
                && confirmation.body["membershipId"].is_string()
                && confirmation.body["membershipId"] == self.data["membershipId"]
        })
    }
    fn mutate(&mut self, method: &'static str, params: Value, cx: &mut Context<Self>) {
        if method == methods::CLOUD_WORKSPACE_DELETION_REQUEST {
            self.admin_request(method, params, cx);
            return;
        }
        self.send(Kind::Mutation, method, params, cx);
    }
    /// Runs a change without a confirmation, flashing `success` once it
    /// lands. Nothing is remembered for a change that wasn't sent.
    pub(super) fn mutate_saying(
        &mut self,
        method: &'static str,
        params: Value,
        success: String,
        cx: &mut Context<Self>,
    ) {
        if self.pending.is_some() {
            return;
        }
        self.mutate(method, params, cx);
        if matches!(self.pending, Some((_, Kind::Mutation))) {
            self.pending_success = Some(success);
        }
    }
    /// Removes a deleted workspace locally and switches to the next available one.
    fn leave_deleted_workspace(&mut self, org: &str, cx: &mut Context<Self>) {
        self.workspaces
            .retain(|row| row["id"].as_str() != Some(org));
        self.data = Value::Null;
        self.welcome = None;
        let next = self
            .workspaces
            .iter()
            .find(|row| !is_legacy_personal(row))
            .or_else(|| self.workspaces.first())
            .and_then(|row| row["id"].as_str())
            .unwrap_or(LEGACY_PERSONAL)
            .to_owned();
        self.select_workspace(next, cx);
    }

    /// Runs the confirmed change.
    fn confirm(&mut self, cx: &mut Context<Self>) {
        let Some(confirmation) = self.confirmation.clone() else {
            return;
        };
        if confirmation.loading {
            return;
        }
        if let Some(expected) = &confirmation.type_to_confirm
            && self.confirm_input.read(cx).value(cx).trim() != expected.trim()
        {
            return;
        }
        self.mutate(confirmation.method, confirmation.body, cx);
    }
    fn cancel_confirmation(&mut self, cx: &mut Context<Self>) {
        let loading_preview = self
            .confirmation
            .as_ref()
            .is_some_and(|confirmation| confirmation.loading);
        if !loading_preview
            && matches!(
                self.pending,
                Some((
                    _,
                    Kind::Mutation
                        | Kind::Preview
                        | Kind::Admin(methods::CLOUD_WORKSPACE_DELETION_REQUEST)
                ))
            )
        {
            return;
        }
        self.confirmation = None;
        self.member_preview = None;
        self.error = None;
        cx.notify();
    }
}

/// Plain-language impact summary for the workspace deletion confirmation dialog.
pub(super) fn deletion_message(preview: Option<&Value>) -> String {
    let Some(preview) = preview else {
        return "Permanently deletes all workspace chats, cloud computers, and automations, removes teammates, and cancels the workspace subscription. Personal accounts and personal AI subscriptions aren't affected; billing history remains.".into();
    };
    let computers = preview["retainedResources"].as_u64().unwrap_or(0) as usize;
    let native_chats = preview["nativeChats"].as_u64().unwrap_or(0) as usize;
    let teammates = preview["teammates"].as_u64().unwrap_or(0) as usize;
    let invites = preview["pendingInvitations"].as_u64().unwrap_or(0) as usize;
    let active_subscription = preview["activeSubscription"].as_bool().unwrap_or(false);

    let mut items = vec![];
    if computers > 0 {
        items.push(style::plural(
            computers,
            "cloud computer",
            "cloud computers",
        ));
    }
    if native_chats > 0 {
        items.push(style::plural(
            native_chats,
            "workspace chat",
            "workspace chats",
        ));
    }
    let first = if items.is_empty() {
        "Deletes all workspace chats and cloud computers".to_owned()
    } else {
        format!("Deletes {}", items.join(" and "))
    };

    let mut removed = vec![];
    if teammates > 0 {
        removed.push(format!(
            "removes {}",
            style::plural(teammates, "teammate", "teammates")
        ));
    }
    if invites > 0 {
        removed.push(format!(
            "cancels {}",
            style::plural(invites, "pending invite", "pending invites")
        ));
    }
    let middle = if removed.is_empty() {
        String::new()
    } else {
        format!(", {}", removed.join(" and "))
    };

    let billing = if active_subscription {
        ", and cancels the active workspace subscription immediately."
    } else {
        ", and cancels the workspace subscription."
    };

    format!(
        "{first}{middle}{billing} Personal accounts and personal AI subscriptions aren't affected; billing history remains."
    )
}

/// The billing lines of a member-change preview.
fn billing_details(preview: &Value) -> Vec<String> {
    if preview["seatBilling"] != true {
        return vec![];
    }
    let mut details = vec![format!(
        "Billable members after this change: {}",
        preview["billableMembers"].as_u64().unwrap_or(0)
    )];
    if let Some(cents) = preview["amountDueCents"].as_i64() {
        details.push(format!(
            "Due now: ${:.2} {}",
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
        details.push(format!(
            "New recurring total: ${:.2}/{}",
            (base as f64 + seat as f64 * count as f64) / 1_000_000.,
            agreement["interval"].as_str().unwrap_or("month")
        ));
    }
    details
}

/// Words for a failure the person can act on, in place of transport text.
pub(super) fn friendly(error: &str) -> String {
    let lower = error.to_lowercase();
    if lower.contains("reconnecting") || lower.contains("not connected") {
        "Can't reach your workspace right now. Check your connection, then try again.".into()
    } else if lower.contains("cloud service is unavailable") {
        "Zuse Cloud didn't answer. Try again in a moment.".into()
    } else if lower.contains("invalid_invitation_email") {
        "That doesn't look like an email address.".into()
    } else {
        error.trim().to_owned()
    }
}

#[cfg(test)]
mod tests;
