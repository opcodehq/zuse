//! Shared plugin management state. Writes are reconciled by reads, never replayed.
use crate::plugins::PluginResponse;
use serde_json::{Value, json};
use std::borrow::Cow;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Removal {
    Connection,
    Server,
}

pub struct Confirmation {
    pub kind: Removal,
    pub label: String,
    tenant: String,
    id: String,
}
impl Confirmation {
    pub fn title(&self) -> &'static str {
        match self.kind {
            Removal::Connection => "Disconnect plugin?",
            Removal::Server => "Remove MCP server?",
        }
    }
    pub fn button(&self) -> &'static str {
        match self.kind {
            Removal::Connection => "Disconnect",
            Removal::Server => "Remove server",
        }
    }
}
struct Pending {
    action: String,
    tenant: Option<String>,
    /// The snapshot a write reconciles: a workspace snapshot also manages
    /// the account's personal plugins, written in their own tenant.
    refresh: Option<String>,
}
#[derive(Default)]
pub struct PluginState {
    pub snapshot: Value,
    pub attempt: Value,
    pub confirmation: Option<Confirmation>,
    pub notice: Option<String>,
    /// Why the last workspace read failed, kept until a snapshot arrives so an
    /// empty page names its cause instead of a generic "unavailable".
    pub load_error: Option<String>,
    pending: Option<Pending>,
    attempt_tenant: Option<String>,
    selection_uncertain: bool,
}
impl PluginState {
    pub fn tenant(&self) -> Option<&str> {
        self.snapshot["tenantId"]
            .as_str()
            .filter(|id| !id.is_empty())
    }
    pub fn active_attempt(&self) -> bool {
        self.attempt["state"] == "pending"
            && self.attempt["id"].is_string()
            && self
                .attempt_tenant
                .as_deref()
                .is_some_and(|tenant| self.manages(tenant))
    }
    /// The tenant of the current sign-in attempt, for polling or cancelling it.
    pub fn attempt_tenant(&self) -> Option<&str> {
        self.attempt_tenant.as_deref()
    }
    /// The account's Personal tenant, as listed by the snapshot.
    pub fn personal_tenant(&self) -> Option<&str> {
        self.snapshot["tenants"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|tenant| tenant["kind"] == "personal")
            .and_then(|tenant| tenant["id"].as_str())
            .or_else(|| self.tenant().filter(|id| id.starts_with("personal:")))
    }
    /// True for a workspace snapshot (which also lists personal plugins).
    pub fn is_workspace(&self) -> bool {
        self.tenant()
            .is_some_and(|tenant| tenant.starts_with("organization:"))
    }
    /// Where new connections go: Personal, also from a workspace snapshot
    /// (members share them afterwards); the snapshot's tenant otherwise.
    pub fn connect_tenant(&self) -> Option<&str> {
        if self.is_workspace() {
            self.personal_tenant().or(self.tenant())
        } else {
            self.tenant()
        }
    }
    /// Whether the caller may add plugins from this snapshot.
    pub fn can_add(&self) -> bool {
        self.snapshot["canManage"] != false
            || self
                .connect_tenant()
                .is_some_and(|tenant| Some(tenant) != self.tenant())
    }
    /// The connection row with this id (or member sign-in id).
    pub fn row(&self, id: &str) -> Option<&Value> {
        self.snapshot["connections"]
            .as_array()?
            .iter()
            .find(|row| row["id"] == id || row["memberConnectionId"] == id)
    }
    /// The tenant that manages a row: its own `tenantId` (personal rows of a
    /// workspace snapshot), else the snapshot's tenant.
    pub fn row_tenant(&self, id: &str) -> Option<&str> {
        self.row(id)
            .and_then(|row| row["tenantId"].as_str())
            .filter(|tenant| !tenant.is_empty())
            .or(self.tenant())
    }
    /// Whether the caller may turn off, rename or disconnect a row.
    pub fn can_manage_row(&self, id: &str) -> bool {
        self.snapshot["canManage"] != false
            || self.row(id).is_some_and(|row| {
                row["tenantId"]
                    .as_str()
                    .is_some_and(|t| Some(t) != self.tenant())
                    || row["memberConnectionId"] == id
            })
    }
    pub fn manages(&self, tenant: &str) -> bool {
        Some(tenant) == self.tenant()
            || Some(tenant) == self.personal_tenant()
            || self.snapshot["connections"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|row| row["tenantId"] == tenant)
    }
    pub fn refresh(&self) -> Value {
        Self::list(if self.selection_uncertain {
            None
        } else {
            self.tenant()
        })
    }
    fn list(tenant: Option<&str>) -> Value {
        match tenant {
            Some(tenant) => json!({"action":"list","tenantId":tenant}),
            None => json!({"action":"list"}),
        }
    }
    pub fn begin_workspace_selection(&mut self, request: Value) -> Result<Value, &'static str> {
        if self.active_attempt() {
            return Err("Finish or cancel the current plugin sign-in first.");
        }
        if request["action"] != "list"
            || request["tenantId"].as_str().is_none_or(|id| id.is_empty())
        {
            return Err("Choose a plugin workspace.");
        }
        let request = self.begin(request)?;
        self.pending.as_mut().unwrap().action = "selectWorkspace".into();
        Ok(request)
    }
    pub fn begin(&mut self, mut request: Value) -> Result<Value, &'static str> {
        if self.pending.is_some() {
            return Err("Wait for the current plugin action to finish.");
        }
        let action = request["action"]
            .as_str()
            .ok_or("Choose a plugin action.")?
            .to_owned();
        if !matches!(
            action.as_str(),
            "list"
                | "connect"
                | "addServer"
                | "addLocalServer"
                | "removeServer"
                | "poll"
                | "cancel"
                | "complete"
                | "disconnect"
                | "setEnabled"
                | "share"
                | "unshare"
        ) {
            return Err("Choose a supported plugin action.");
        }
        if action == "list" && request["tenantId"].is_null() && !self.selection_uncertain {
            if let Some(tenant) = self.tenant() {
                request["tenantId"] = json!(tenant);
            }
        }
        let tenant = request["tenantId"].as_str().map(str::to_owned);
        if action != "list" {
            let Some(target) = tenant.as_deref().filter(|tenant| self.manages(tenant)) else {
                return Err("Refresh the selected workspace before changing plugins.");
            };
            // Members manage their personal plugins and their own sign-ins,
            // and share or sign in for workspace plugins; the service checks
            // each row. Adding workspace plugins directly needs an admin.
            let member = Some(target) != self.tenant()
                || matches!(
                    action.as_str(),
                    "share" | "unshare" | "poll" | "cancel" | "complete" | "disconnect"
                )
                || (action == "connect"
                    && (request["workspacePluginId"].is_string()
                        || request["reconnectConnectionId"].is_string()));
            if self.snapshot["canManage"] == false && !member {
                return Err("Only workspace administrators can manage these connections.");
            }
        }
        if self.active_attempt()
            && ((action == "list" && tenant.as_deref() != self.tenant())
                || !matches!(action.as_str(), "list" | "poll" | "cancel" | "complete"))
        {
            return Err("Finish or cancel the current plugin sign-in first.");
        }
        if matches!(action.as_str(), "poll" | "cancel")
            && (!self.active_attempt() || request["attemptId"] != self.attempt["id"])
        {
            return Err("This plugin sign-in is no longer active. Refresh connections.");
        }
        if !matches!(action.as_str(), "removeServer" | "list") {
            self.confirmation = None;
        }
        if action != "list" && action != "poll" {
            self.notice = None;
        }
        let refresh = if action == "list" {
            tenant.clone()
        } else {
            self.tenant().map(str::to_owned)
        };
        self.pending = Some(Pending {
            action,
            tenant,
            refresh,
        });
        Ok(request)
    }
    /// What an empty plugins page says when no snapshot is loaded and nothing
    /// is in flight: the last read's failure when there was one.
    pub fn unavailable_message(&self) -> String {
        match &self.load_error {
            Some(error) => format!("Plugins are unavailable: {error}"),
            None => "Plugins are unavailable. Refresh to try again.".into(),
        }
    }
    /// True while a request has been prepared and its reply is outstanding.
    pub fn is_pending(&self) -> bool {
        self.pending.is_some()
    }
    /// Forget an outstanding request whose reply will never be read (it timed
    /// out or its transport was replaced). Like [`Self::failed`] it never
    /// replays the request; unlike it, the caller decides what to read next.
    pub fn abandon(&mut self) {
        if let Some(pending) = self.pending.take() {
            self.selection_uncertain |= pending.action == "selectWorkspace";
        }
    }
    /// [`Self::failed`] with the service's reason. A failed read keeps the
    /// reason as [`Self::load_error`]; a failed write reports it in the notice.
    pub fn failed_with(&mut self, error: impl Into<String>) -> Option<Value> {
        let error = error.into();
        let read = self
            .pending
            .as_ref()
            .is_some_and(|pending| matches!(pending.action.as_str(), "list" | "selectWorkspace"));
        let next = self.failed();
        if read {
            self.load_error = Some(error);
        } else {
            self.notice = Some(match self.notice.take() {
                Some(notice) => format!("{error} {notice}"),
                None => error,
            });
        }
        next
    }
    pub fn apply(&mut self, response: &Value) -> Result<Option<Value>, Cow<'static, str>> {
        if self.pending.is_none() {
            return Err("No plugin request is awaiting a response.".into());
        }
        let decoded = serde_json::from_value::<PluginResponse>(response.clone()).map_err(|error| {
            format!("The plugin service returned an invalid response ({error}). Refresh connections.")
        })?;
        self.apply_decoded(response, decoded).map_err(Cow::Borrowed)
    }
    fn apply_decoded(
        &mut self,
        response: &Value,
        decoded: PluginResponse,
    ) -> Result<Option<Value>, &'static str> {
        let pending = self
            .pending
            .as_ref()
            .ok_or("No plugin request is awaiting a response.")?;
        match decoded {
            PluginResponse::Snapshot { ref tenant_id, .. } => {
                if !matches!(pending.action.as_str(), "list" | "selectWorkspace")
                    || pending
                        .tenant
                        .as_deref()
                        .is_some_and(|tenant| tenant != tenant_id)
                {
                    return Err(
                        "The plugin service returned a different workspace. Refresh connections.",
                    );
                }
                let changed = self.tenant() != Some(tenant_id.as_str());
                if changed || self.attempt["state"] != "pending" {
                    self.attempt = Value::Null;
                    self.attempt_tenant = None;
                }
                if changed {
                    self.notice = None;
                }
                self.selection_uncertain = false;
                self.load_error = None;
                self.snapshot = response.clone();
                if self.confirmation.as_ref().is_some_and(|c| {
                    !self.manages(&c.tenant) || self.removable(c.kind, &c.id).is_none()
                }) {
                    self.confirmation = None;
                }
                self.pending = None;
                Ok(None)
            }
            PluginResponse::Attempt { ref state, .. } => {
                if !matches!(
                    pending.action.as_str(),
                    "connect" | "addServer" | "addLocalServer" | "poll" | "complete"
                ) || !matches!(
                    state.as_str(),
                    "pending" | "connected" | "failed" | "cancelled"
                ) {
                    return Err(
                        "The plugin service returned an invalid connection state. Refresh connections.",
                    );
                }
                let tenant = pending.tenant.clone();
                if pending.action == "poll" && response["id"] != self.attempt["id"] {
                    return Err(
                        "The plugin service returned a different sign-in attempt. Refresh connections.",
                    );
                }
                let refresh = pending.refresh.clone();
                self.attempt = response.clone();
                self.attempt_tenant = tenant.clone();
                self.notice = match state.as_str() {
                    "failed" => Some("Plugin connection failed. Try connecting again.".into()),
                    "cancelled" => Some("Plugin sign-in canceled.".into()),
                    _ => None,
                };
                self.pending = None;
                Ok((state != "pending").then(|| Self::list(refresh.as_deref())))
            }
            PluginResponse::Ok => {
                if !matches!(
                    pending.action.as_str(),
                    "removeServer"
                        | "disconnect"
                        | "setEnabled"
                        | "cancel"
                        | "complete"
                        | "share"
                        | "unshare"
                ) {
                    return Err(
                        "The plugin service did not confirm the requested action. Refresh connections.",
                    );
                }
                if pending.action == "removeServer" {
                    self.confirmation = None;
                }
                let next = Self::list(pending.refresh.as_deref());
                if matches!(pending.action.as_str(), "cancel" | "complete") {
                    self.attempt = Value::Null;
                    self.attempt_tenant = None;
                    self.notice =
                        (pending.action == "cancel").then(|| "Plugin sign-in canceled.".into());
                }
                self.pending = None;
                Ok(Some(next))
            }
        }
    }
    pub fn failed(&mut self) -> Option<Value> {
        let pending = self.pending.take()?;
        if pending.action == "selectWorkspace" {
            self.selection_uncertain = true;
            self.notice = Some(
                "Workspace selection could not be confirmed. Refreshing the saved selection."
                    .into(),
            );
            Some(self.refresh())
        } else if pending.action == "list" {
            None
        } else {
            self.notice = Some(
                "The plugin action could not be confirmed. Check connections before trying again."
                    .into(),
            );
            Some(Self::list(pending.refresh.as_deref()))
        }
    }
    pub fn interrupted(&mut self) {
        if let Some(pending) = self.pending.take() {
            self.selection_uncertain |= pending.action == "selectWorkspace";
            self.notice = Some(
                "Connection interrupted. Check refreshed connections before trying an action again.".into(),
            );
        }
        self.confirmation = None;
    }
    fn removable(&self, kind: Removal, id: &str) -> Option<&Value> {
        let (key, id_field) = match kind {
            Removal::Connection => ("connections", "id"),
            Removal::Server => ("catalog", "id"),
        };
        self.snapshot[key].as_array()?.iter().find(|row| {
            (row[id_field] == id
                || (kind == Removal::Connection && row["memberConnectionId"] == id))
                && (kind != Removal::Server || row["custom"] == true)
        })
    }
    pub fn ask_removal(&mut self, kind: Removal, id: &str) -> Result<(), &'static str> {
        if self.pending.is_some() || self.active_attempt() {
            return Err("Finish the current plugin action first.");
        }
        let allowed = match kind {
            Removal::Connection => self.can_manage_row(id),
            Removal::Server => self.snapshot["canManage"] != false,
        };
        if !allowed {
            return Err("Only workspace administrators can manage these connections.");
        }
        let tenant = match kind {
            Removal::Connection => self.row_tenant(id),
            Removal::Server => self.tenant(),
        }
        .ok_or("Choose a workspace first.")?
        .to_owned();
        let row = self
            .removable(kind, id)
            .ok_or("This connection or custom server is no longer available.")?;
        let label = row[if kind == Removal::Connection {
            "label"
        } else {
            "name"
        }]
        .as_str()
        .unwrap_or("Plugin")
        .to_owned();
        self.confirmation = Some(Confirmation {
            kind,
            label,
            tenant,
            id: id.into(),
        });
        Ok(())
    }
    pub fn confirm_removal(&mut self) -> Result<Value, &'static str> {
        if self.pending.is_some() {
            return Err("Wait for the current plugin action to finish.");
        }
        let confirmed = self
            .confirmation
            .as_ref()
            .ok_or("Choose a connection or custom server to remove.")?;
        let allowed = match confirmed.kind {
            Removal::Connection => self.can_manage_row(&confirmed.id),
            Removal::Server => self.snapshot["canManage"] != false,
        };
        if !allowed
            || !self.manages(&confirmed.tenant)
            || self.removable(confirmed.kind, &confirmed.id).is_none()
        {
            self.confirmation = None;
            return Err("Connections changed. Review them before removing anything.");
        }
        let request = match confirmed.kind {
            Removal::Connection => {
                json!({"action":"disconnect","tenantId":confirmed.tenant,"connectionId":confirmed.id})
            }
            Removal::Server => {
                json!({"action":"removeServer","tenantId":confirmed.tenant,"pluginId":confirmed.id})
            }
        };
        if confirmed.kind != Removal::Server {
            self.confirmation = None;
        }
        Ok(request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn workspace_snapshots_manage_personal_rows_in_their_own_tenant_and_reconcile_the_workspace() {
        let mut state = PluginState::default();
        state
            .begin(json!({"action":"list","tenantId":"organization:team"}))
            .unwrap();
        let mut response = snapshot("organization:team");
        response["canManage"] = json!(false);
        response["tenants"] = json!([{"id":"personal:me","kind":"personal","name":"Personal"},{"id":"organization:team","kind":"organization","name":"Team"}]);
        response["connections"] = json!([
            {"id":"mine","pluginId":"custom","label":"My tools","owner":"user","state":"connected","createdAt":0,"tenantId":"personal:me","canShare":true},
            {"id":"shared","pluginId":"catalog","label":"Team tools","owner":"organization","state":"needs-auth","createdAt":0,"signIn":"member","sharedBy":{"membershipId":"m1","name":"Ada"}},
            {"id":"each","pluginId":"catalog","label":"Each","owner":"organization","state":"connected","createdAt":0,"signIn":"member","memberConnectionId":"own"}
        ]);
        state.apply(&response).unwrap();
        assert_eq!(state.connect_tenant(), Some("personal:me"));
        assert!(state.can_add());
        assert_eq!(state.row_tenant("mine"), Some("personal:me"));
        assert_eq!(state.row_tenant("shared"), Some("organization:team"));
        assert!(state.can_manage_row("mine") && state.can_manage_row("own"));
        assert!(!state.can_manage_row("shared"));
        // A member cannot add to the workspace directly or toggle its plugins…
        assert!(state.begin(json!({"action":"setEnabled","tenantId":"organization:team","connectionId":"shared","enabled":false})).is_err());
        assert!(state.begin(json!({"action":"connect","tenantId":"organization:team","pluginId":"catalog","label":"","requestId":"r"})).is_err());
        // …but shares a personal plugin and the write reconciles the workspace.
        let share = json!({"action":"share","tenantId":"organization:team","connectionId":"mine","label":"Team custom","signIn":"shared"});
        state.begin(share).unwrap();
        assert_eq!(
            state.apply(&json!({"kind":"ok"})).unwrap(),
            Some(json!({"action":"list","tenantId":"organization:team"}))
        );
        state.apply(&response).ok();
        // Personal writes go to Personal and still refresh the workspace view.
        state
            .begin(json!({"action":"disconnect","tenantId":"personal:me","connectionId":"mine"}))
            .unwrap();
        assert_eq!(
            state.apply(&json!({"kind":"ok"})).unwrap(),
            Some(json!({"action":"list","tenantId":"organization:team"}))
        );
        state
            .begin(json!({"action":"list","tenantId":"organization:team"}))
            .unwrap();
        state.apply(&response).unwrap();
        // Signing in for a workspace plugin, and removing your own sign-in.
        state.begin(json!({"action":"connect","tenantId":"organization:team","pluginId":"catalog","label":"","requestId":"r","workspacePluginId":"shared"})).unwrap();
        state.apply(&attempt("r", "pending")).unwrap();
        assert!(state.active_attempt());
        assert_eq!(state.attempt_tenant(), Some("organization:team"));
        state
            .begin(json!({"action":"cancel","tenantId":"organization:team","attemptId":"r"}))
            .unwrap();
        state.apply(&json!({"kind":"ok"})).unwrap();
        state.ask_removal(Removal::Connection, "own").unwrap();
        assert_eq!(
            state.confirm_removal().unwrap(),
            json!({"action":"disconnect","tenantId":"organization:team","connectionId":"own"})
        );
        // Another tenant stays out of reach.
        assert!(
            state
                .begin(
                    json!({"action":"disconnect","tenantId":"personal:other","connectionId":"mine"})
                )
                .is_err()
        );
    }
    fn snapshot(tenant: &str) -> Value {
        json!({"kind":"snapshot","canManage":true,"tenants":[{"id":tenant,"kind":"organization","name":"Team"}],"tenantId":tenant,"endpoint":"https://fixture.invalid","catalog":[{"id":"custom","name":"Custom tools","description":"Fixture","custom":true},{"id":"catalog","name":"Catalog tools","description":"Fixture"}],"connections":[{"id":"connection","pluginId":"custom","label":"Shared tools","owner":"owner","state":"connected","createdAt":0,"enabled":true}]})
    }
    fn loaded() -> PluginState {
        let mut state = PluginState::default();
        state
            .begin(json!({"action":"list","tenantId":"organization:team"}))
            .unwrap();
        state.apply(&snapshot("organization:team")).unwrap();
        state
    }
    fn attempt(id: &str, state: &str) -> Value {
        json!({"kind":"attempt","id":id,"connectionId":"connection","state":state,"authorizationUrl":"https://auth.example/authorize","expiresAt":100,"pluginId":"custom"})
    }
    #[test]
    fn plugin_responses_cannot_cross_workspaces_or_signin_attempts() {
        let mut state = loaded();
        let before = state.snapshot.clone();
        state.begin(json!({"action":"list"})).unwrap();
        assert!(state.apply(&snapshot("personal:other")).is_err());
        assert_eq!(state.snapshot, before);
        state.failed();
        state
            .begin(json!({"action":"connect","tenantId":"organization:team"}))
            .unwrap();
        state.apply(&attempt("first", "pending")).unwrap();
        state
            .begin(json!({"action":"poll","tenantId":"organization:team","attemptId":"first"}))
            .unwrap();
        assert!(state.apply(&attempt("second", "connected")).is_err());
        assert_eq!(state.attempt["id"], "first");
        state.failed();
    }
}
