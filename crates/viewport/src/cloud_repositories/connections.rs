//! Agent accounts: who pays for a cloud chat's model, in order. Your own
//! connections run first, then the workspace's, then Zuse credits. Keys are
//! added through the connection form in `agents`; this orders them, edits
//! their routing and holds the workspace's model policy.
mod allowed_models;
mod policy;
use super::form;
use super::presentation::MenuItem;
use super::*;
use crate::cloud_settings::kit::{self, Tone};
use std::collections::VecDeque;
use std::rc::Rc;
use zuse_protocol::cloud_computers::AgentId;
use zuse_protocol::cloud_connections::ConnectionOwner;

pub(super) struct ConnectionsView {
    /// `CLOUD_MODEL_PREFERENCES`: every key connection with its scope,
    /// priority and routing.
    preferences: Option<Value>,
    /// `CLOUD_MODEL_POLICY` as saved (workspaces only).
    policy: Option<Value>,
    /// The caller's workspace role, from `CLOUD_WORKSPACE_TEAM`.
    role: Option<String>,
    /// The connection whose routing editor is open.
    pub(super) selected: Option<Value>,
    protocol: Option<&'static str>,
    models: Entity<TextInput>,
    endpoint: Entity<TextInput>,
    /// Policy draft; saved through the unsaved bar. `every_model` leaves
    /// `allowed` empty, which is how the server knows it. Both off is a
    /// choice still to be made, never saved as every model.
    allow_personal: bool,
    every_model: bool,
    allowed: Vec<String>,
    /// The allowed-models picker: open, its search, and the models the
    /// workspace's cloud chats can run (`CLOUD_CONTEXT`'s catalogs).
    model_menu: bool,
    model_search: Entity<TextInput>,
    /// The picker's highlighted row; `None` is its first match.
    model_active: Option<allowed_models::Item>,
    model_scroll: ScrollHandle,
    catalog: Vec<ModelGroup>,
    /// `CLOUD_MODEL_POLICY`'s `creditCatalog`: every Zuse-credit model, sent
    /// to policy editors because `CLOUD_CONTEXT` lists only the ones the saved
    /// policy allows. Merged into `catalog`; older servers leave it null.
    credit_catalog: Value,
    /// The catalog request failed; the picker says so and offers a retry.
    catalog_error: Option<String>,
    /// Agent connections changed since the catalog loaded: opening the
    /// picker loads it again.
    catalog_stale: bool,
    /// Remaining priority writes for a reorder, one request at a time.
    queue: VecDeque<Value>,
    pub error: Option<String>,
}

impl ConnectionsView {
    pub fn new(window: &mut Window, cx: &mut Context<RepositoryPanel>) -> Self {
        let models = cx.new(|cx| TextInput::new("Every model the key can run", window, cx));
        let endpoint = cx.new(|cx| TextInput::new("https://gateway.example/v1", window, cx));
        let model_search = cx.new(|cx| TextInput::new("Search models", window, cx));
        for input in [&models, &endpoint, &model_search] {
            cx.observe(input, |_, _, cx| cx.notify()).detach();
        }
        Self {
            preferences: None,
            policy: None,
            role: None,
            selected: None,
            protocol: None,
            models,
            endpoint,
            allow_personal: true,
            every_model: true,
            allowed: Vec::new(),
            model_menu: false,
            model_search,
            model_active: None,
            model_scroll: ScrollHandle::new(),
            catalog: Vec::new(),
            credit_catalog: Value::Null,
            catalog_error: None,
            catalog_stale: false,
            queue: VecDeque::new(),
            error: None,
        }
    }
    pub fn reset(&mut self, cx: &mut Context<RepositoryPanel>) {
        self.preferences = None;
        self.policy = None;
        self.role = None;
        self.selected = None;
        self.protocol = None;
        self.allow_personal = true;
        self.every_model = true;
        self.allowed.clear();
        self.model_menu = false;
        self.model_active = None;
        self.catalog.clear();
        self.credit_catalog = Value::Null;
        self.catalog_error = None;
        self.catalog_stale = false;
        self.queue.clear();
        self.error = None;
        for input in [&self.models, &self.endpoint, &self.model_search] {
            input.update(cx, |input, cx| input.set_value(String::new(), cx));
        }
    }
    fn take_allowed(&mut self, saved: &Value) {
        self.allowed = owned(saved);
        self.every_model = self.allowed.is_empty();
    }
    /// Every model was turned off and none picked yet.
    pub(super) fn no_models(&self) -> bool {
        !self.every_model && self.allowed.is_empty()
    }
    /// Owners and admins manage workspace keys and the policy.
    pub(super) fn admin(&self) -> bool {
        matches!(self.role.as_deref(), Some("owner" | "admin"))
    }
    fn saved_allow_personal(&self) -> bool {
        self.policy
            .as_ref()
            .is_none_or(|p| p["allowPersonalKeys"] != false)
    }
}

/// One provider's models in the allowed-models picker.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ModelGroup {
    /// Harness id, e.g. `claude-code`, for the provider icon.
    pub provider: String,
    pub name: String,
    /// `(id, label)`.
    pub models: Vec<(String, String)>,
}

/// Every model a cloud chat in this workspace can pick, by provider:
/// `CLOUD_CONTEXT`'s account catalog plus each computer provider's, without
/// repeats. These are the ids the policy matches.
pub(super) fn model_groups(context: &Value) -> Vec<ModelGroup> {
    let catalogs = std::iter::once(&context["agentCatalog"]).chain(
        context["providerAgentCatalogs"]
            .as_object()
            .into_iter()
            .flat_map(|catalogs| catalogs.values()),
    );
    let mut groups: Vec<ModelGroup> = Vec::new();
    for catalog in catalogs {
        add_catalog(&mut groups, catalog);
    }
    groups
}

/// Adds one `{providers: [...]}` catalog's models to the picker's groups,
/// skipping ids already listed.
fn add_catalog(groups: &mut Vec<ModelGroup>, catalog: &Value) {
    for provider in catalog["providers"].as_array().into_iter().flatten() {
        let Some(id) = provider["id"].as_str() else {
            continue;
        };
        let at = match groups.iter().position(|g| g.provider == id) {
            Some(at) => at,
            None => {
                groups.push(ModelGroup {
                    provider: id.to_owned(),
                    name: provider["name"].as_str().unwrap_or(id).to_owned(),
                    models: Vec::new(),
                });
                groups.len() - 1
            }
        };
        let group = &mut groups[at];
        for model in provider["models"].as_array().into_iter().flatten() {
            let Some(model_id) = model["id"].as_str().filter(|m| !m.is_empty()) else {
                continue;
            };
            if group.models.iter().any(|(m, _)| m == model_id) {
                continue;
            }
            let label = model["label"]
                .as_str()
                .filter(|l| !l.is_empty())
                .unwrap_or(model_id);
            group.models.push((model_id.to_owned(), label.to_owned()));
        }
    }
    groups.retain(|g| !g.models.is_empty());
}

/// A model's name in the picker, else the shared resolver's
/// ([`zuse_protocol::model_names`]): never the raw id.
pub(super) fn model_label(groups: &[ModelGroup], id: &str) -> String {
    let row = groups
        .iter()
        .flat_map(|g| &g.models)
        .find(|(m, _)| m == id)
        .map(|(_, label)| label.as_str());
    zuse_protocol::model_names::name(id, row)
}

/// The picker's trigger: "Every model", or up to two names and a count of
/// the rest ("Sonnet 5, GPT-5.5 +1").
pub(super) fn allowed_summary(groups: &[ModelGroup], allowed: &[String]) -> String {
    if allowed.is_empty() {
        return "Every model".into();
    }
    let names: Vec<String> = allowed
        .iter()
        .take(2)
        .map(|id| model_label(groups, id))
        .collect();
    let mut summary = names.join(", ");
    if allowed.len() > 2 {
        summary.push_str(&format!(" +{}", allowed.len() - 2));
    }
    summary
}

pub(super) fn model_list(text: &str) -> Vec<String> {
    text.split([',', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}
fn strings(value: &Value) -> Vec<&str> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}
fn list_text(value: &Value) -> String {
    strings(value).join(", ")
}
fn owned(value: &Value) -> Vec<String> {
    strings(value).into_iter().map(str::to_owned).collect()
}
/// "Every model", "gpt-x" or "4 models".
fn serves(value: &Value) -> String {
    let models = strings(value);
    match models.len() {
        0 => "Every model".into(),
        1..=2 => models.join(", "),
        count => format!("{count} models"),
    }
}
/// Provider behind an API-key connection's agent.
fn key_provider(agent: &str) -> &str {
    match agent {
        "claude" => "Anthropic",
        "codex" => "OpenAI",
        "grok" => "xAI",
        other if other.starts_with("custom-") => "Custom endpoint",
        other => other,
    }
}
fn glyph(agent: &str, subscription: bool) -> &'static str {
    match agent {
        "claude" => "claude-mark",
        "codex" if subscription => "codex-mark",
        "codex" => "openai-mark",
        "grok" => "grok-mark",
        "antigravity" => "antigravity-mark",
        _ => "key-minimalistic",
    }
}
fn parse_agent(agent: &str) -> Option<AgentId> {
    match agent {
        "claude" => Some(AgentId::Claude),
        "codex" => Some(AgentId::Codex),
        "grok" => Some(AgentId::Grok),
        "antigravity" => Some(AgentId::Antigravity),
        _ => None,
    }
}
fn gateway_host(endpoint: &str) -> &str {
    endpoint
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap_or(endpoint)
}
/// Second line under a key connection: provider, route and what it serves.
pub(super) fn key_subtitle(row: &Value) -> String {
    let agent = row["agent"].as_str().unwrap_or("");
    let route = match row["endpoint"].as_str() {
        Some(endpoint) => format!("via {}", gateway_host(endpoint)),
        None => "API key".into(),
    };
    format!(
        "{} {route} · {}",
        key_provider(agent),
        serves(&row["allowedModels"])
    )
}
fn same_connection(a: &Value, b: &Value) -> bool {
    a["connectionId"] == b["connectionId"] && a["owner"] == b["owner"]
}
fn item(
    id: impl Into<SharedString>,
    glyph: &'static str,
    label: &'static str,
    danger: bool,
    run: impl Fn(&mut RepositoryPanel, &mut Window, &mut Context<RepositoryPanel>) + 'static,
) -> MenuItem {
    MenuItem {
        id: id.into(),
        glyph,
        label: label.into(),
        danger,
        run: Rc::new(run),
    }
}
/// A small segmented control (Appearance settings' pattern).
pub(super) fn segmented<T: Copy + PartialEq + 'static>(
    id: &'static str,
    options: &[(T, &'static str)],
    selected: T,
    enabled: bool,
    cx: &mut Context<RepositoryPanel>,
    select: impl Fn(&mut RepositoryPanel, T, &mut Context<RepositoryPanel>) + Copy + 'static,
) -> Stateful<Div> {
    let mut control = row()
        .id(id)
        .role(Role::RadioGroup)
        .flex_none()
        .p(px(2.))
        .rounded(px(8.))
        .border_1()
        .border_color(palette::rgb(BORDER).opacity(0.6))
        .bg(s::frame_bg());
    for (index, (value, label)) in options.iter().copied().enumerate() {
        let on = value == selected;
        control = control.child(
            s::choice(SharedString::from(format!("{id}-{index}")), label, on)
                .h(px(24.))
                .flex()
                .items_center()
                .when(on, |choice| choice.bg(palette::rgb(crate::shell::BG)))
                .when(!enabled && !on, |choice| choice.opacity(0.5))
                .when(enabled, |choice| {
                    choice.on_click(cx.listener(move |this, _, _, cx| {
                        select(this, value, cx);
                        cx.notify();
                    }))
                }),
        );
    }
    control
}

impl RepositoryPanel {
    /// Reads the connection order and, in a workspace, its policy and the
    /// caller's role.
    pub(super) fn load_connections(&mut self, cx: &mut Context<Self>) {
        self.call(
            "model-preferences",
            methods::CLOUD_MODEL_PREFERENCES,
            json!({}),
            cx,
        );
        if self.owner.as_ref().is_some_and(|o| o.1.is_some()) {
            self.call("model-policy", methods::CLOUD_MODEL_POLICY, json!({}), cx);
            self.call("model-role", methods::CLOUD_WORKSPACE_TEAM, json!({}), cx);
            self.load_model_catalog(cx);
        }
    }
    /// The models cloud chats can run, for the policy picker. The policy
    /// draft is left alone.
    pub(super) fn load_model_catalog(&mut self, cx: &mut Context<Self>) {
        self.connections.catalog_stale = false;
        self.call("model-catalog", methods::CLOUD_CONTEXT, json!({}), cx);
    }
    /// Agent connections changed: reload the catalog now if the picker is
    /// open, otherwise when it next opens.
    pub(super) fn invalidate_model_catalog(&mut self, cx: &mut Context<Self>) {
        if !self.owner.as_ref().is_some_and(|o| o.1.is_some()) {
            return;
        }
        if self.connections.model_menu {
            self.load_model_catalog(cx);
        } else {
            self.connections.catalog_stale = true;
        }
    }
    pub(super) fn receive_connections(
        &mut self,
        kind: &str,
        result: Result<Value, String>,
        cx: &mut Context<Self>,
    ) {
        let data = match result {
            Ok(data) => data,
            Err(error) => {
                if kind == "model-update" {
                    self.connections.queue.clear();
                }
                // A missing role only hides admin actions; a missing
                // catalog leaves saved models listed by id, and the picker
                // reports it with a retry.
                if kind == "model-catalog" {
                    self.connections.catalog_error = Some(error);
                } else if kind != "model-role" {
                    self.connections.error = Some(error);
                }
                cx.notify();
                return;
            }
        };
        self.connections.error = None;
        match kind {
            "model-preferences" => self.connections.preferences = Some(data),
            "model-policy" | "model-policy-update" => {
                self.connections.allow_personal = data["allowPersonalKeys"] != false;
                self.connections.take_allowed(&data["allowedModels"]);
                if !data["creditCatalog"].is_null() {
                    self.connections.credit_catalog = data["creditCatalog"].clone();
                    add_catalog(&mut self.connections.catalog, &data["creditCatalog"]);
                }
                self.connections.policy = Some(data);
                if kind == "model-policy-update" {
                    self.call(
                        "model-preferences",
                        methods::CLOUD_MODEL_PREFERENCES,
                        json!({}),
                        cx,
                    );
                }
            }
            "model-role" => {
                self.connections.role = data["role"].as_str().map(str::to_owned);
            }
            "model-catalog" => {
                self.connections.catalog = model_groups(&data);
                add_catalog(
                    &mut self.connections.catalog,
                    &self.connections.credit_catalog,
                );
                self.connections.catalog_error = None;
            }
            "model-update" => {
                if let Some(next) = self.connections.queue.pop_front() {
                    self.call(
                        "model-update",
                        methods::CLOUD_MODEL_PREFERENCES_UPDATE,
                        next,
                        cx,
                    );
                    return;
                }
                self.connections.selected = None;
                self.call(
                    "model-preferences",
                    methods::CLOUD_MODEL_PREFERENCES,
                    json!({}),
                    cx,
                );
            }
            _ => {}
        }
        cx.notify();
    }
    fn key_rows(&self, scope: &str) -> Vec<Value> {
        let mut rows: Vec<Value> = self
            .connections
            .preferences
            .as_ref()
            .and_then(|data| data["connections"].as_array())
            .into_iter()
            .flatten()
            .filter(|row| row["owner"] == scope)
            .cloned()
            .collect();
        // Keep the server's order for equal priorities.
        rows.sort_by_key(|row| row["priority"].as_i64().unwrap_or(0));
        rows
    }
    fn account_label(&self, connection: &Value) -> Option<String> {
        self.agents
            .connections()
            .iter()
            .find(|row| Some(row.connection_id.as_str()) == connection.as_str())
            .and_then(|row| row.account_label.as_deref())
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .map(str::to_owned)
    }
    /// Moves one connection within its scope and writes the resulting order
    /// as priorities 0..n, one request at a time.
    pub(super) fn move_connection(
        &mut self,
        scope: &str,
        index: usize,
        up: bool,
        cx: &mut Context<Self>,
    ) {
        let mut rows = self.key_rows(scope);
        let target = if up {
            index.checked_sub(1)
        } else {
            Some(index + 1)
        };
        let Some(target) = target.filter(|target| *target < rows.len()) else {
            return;
        };
        rows.swap(index, target);
        self.connections.queue.clear();
        for (priority, row) in rows.iter_mut().enumerate() {
            if row["priority"].as_i64() == Some(priority as i64) {
                continue;
            }
            row["priority"] = json!(priority);
            self.connections.queue.push_back(json!({
                "connectionId": row["connectionId"],
                "scope": scope,
                "priority": priority,
                "allowedModels": strings(&row["allowedModels"]),
                "endpoint": row["endpoint"],
                "protocol": row["protocol"],
            }));
        }
        // Show the new order now; the read after the last write confirms it.
        if let Some(data) = self.connections.preferences.as_mut() {
            let others: Vec<Value> = data["connections"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|row| row["owner"] != scope)
                .cloned()
                .collect();
            let ordered = if scope == "personal" {
                rows.into_iter().chain(others).collect::<Vec<_>>()
            } else {
                others.into_iter().chain(rows).collect()
            };
            data["connections"] = json!(ordered);
        }
        if let Some(first) = self.connections.queue.pop_front() {
            self.call(
                "model-update",
                methods::CLOUD_MODEL_PREFERENCES_UPDATE,
                first,
                cx,
            );
        }
        cx.notify();
    }
    fn edit_routing(&mut self, row: Value, cx: &mut Context<Self>) {
        if self
            .connections
            .selected
            .as_ref()
            .is_some_and(|selected| same_connection(selected, &row))
        {
            self.connections.selected = None;
            cx.notify();
            return;
        }
        self.connections.protocol = match row["protocol"].as_str() {
            Some("messages") => Some("messages"),
            Some("responses") => Some("responses"),
            Some("chat-completions") => Some("chat-completions"),
            _ => None,
        };
        self.connections.models.update(cx, |input, cx| {
            input.set_value(list_text(&row["allowedModels"]), cx)
        });
        self.connections.endpoint.update(cx, |input, cx| {
            input.set_value(row["endpoint"].as_str().unwrap_or("").into(), cx)
        });
        self.connections.selected = Some(row);
        cx.notify();
    }
    fn save_routing(&mut self, cx: &mut Context<Self>) {
        let Some(selected) = self.connections.selected.clone() else {
            return;
        };
        let endpoint = self
            .connections
            .endpoint
            .read(cx)
            .value(cx)
            .trim()
            .to_owned();
        if endpoint.is_empty() != self.connections.protocol.is_none() {
            self.connections.error = Some(if endpoint.is_empty() {
                "Add the gateway URL, or choose Provider default.".into()
            } else {
                "Choose the protocol your gateway speaks.".into()
            });
            cx.notify();
            return;
        }
        let allowed = model_list(&self.connections.models.read(cx).value(cx));
        self.connections.queue.clear();
        self.connections.error = None;
        self.call(
            "model-update",
            methods::CLOUD_MODEL_PREFERENCES_UPDATE,
            json!({
                "connectionId": selected["connectionId"],
                "scope": selected["owner"],
                "priority": selected["priority"].as_i64().unwrap_or(0),
                "allowedModels": allowed,
                "endpoint": (!endpoint.is_empty()).then_some(endpoint),
                "protocol": self.connections.protocol,
            }),
            cx,
        );
        cx.notify();
    }
    fn disconnect_connection(&mut self, id: String, cx: &mut Context<Self>) {
        self.connections.selected = None;
        self.call(
            "agent-disconnect",
            methods::CLOUD_AGENT_DISCONNECT,
            json!({"connectionId":id}),
            cx,
        );
    }
    pub(super) fn policy_dirty(&self, _cx: &App) -> bool {
        let Some(policy) = &self.connections.policy else {
            return false;
        };
        let mut draft: Vec<&str> = self
            .connections
            .allowed
            .iter()
            .map(String::as_str)
            .collect();
        let mut saved = strings(&policy["allowedModels"]);
        draft.sort_unstable();
        saved.sort_unstable();
        self.connections.allow_personal != self.connections.saved_allow_personal()
            || self.connections.no_models()
            || draft != saved
    }
    fn reset_policy(&mut self, cx: &mut Context<Self>) {
        let Some(policy) = self.connections.policy.clone() else {
            return;
        };
        self.connections.allow_personal = policy["allowPersonalKeys"] != false;
        self.connections.take_allowed(&policy["allowedModels"]);
        self.connections.model_menu = false;
        cx.notify();
    }
    pub(super) fn save_policy(&mut self, cx: &mut Context<Self>) {
        let Some(policy) = &self.connections.policy else {
            return;
        };
        if !self.connections.admin() || self.connections_busy() || self.connections.no_models() {
            return;
        }
        let allowed = self.connections.allowed.clone();
        self.connections.model_menu = false;
        self.call(
            "model-policy-update",
            methods::CLOUD_MODEL_POLICY_UPDATE,
            json!({
                "expectedRevision": policy["revision"].as_i64().unwrap_or(0),
                "allowPersonalKeys": self.connections.allow_personal,
                "allowedModels": allowed,
            }),
            cx,
        );
        cx.notify();
    }
    fn connections_busy(&self) -> bool {
        self.pending
            .values()
            .any(|p| matches!(p.kind, "model-update" | "model-policy-update"))
    }

    /// Opens the connection form for a new connection of `agent`.
    fn add_connection(
        &mut self,
        agent: AgentId,
        ownership: ConnectionOwner,
        cx: &mut Context<Self>,
    ) {
        let owner = self.owner.clone();
        self.select_agent_target(agent, None, owner, cx);
        self.agents.set_form_owner(ownership);
        cx.notify();
    }

    fn add_menu(
        &self,
        ownership: ConnectionOwner,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let workspace = ownership == ConnectionOwner::Shared;
        let id: SharedString = if workspace {
            "cloud-connections-add-workspace".into()
        } else {
            "cloud-connections-add-personal".into()
        };
        // Antigravity signs in with each person's own Google account, so
        // a workspace never adds one.
        let options: &[(AgentId, &'static str, &'static str)] = if workspace {
            &[
                (AgentId::Claude, "Anthropic key", "claude-mark"),
                (AgentId::Codex, "OpenAI key", "openai-mark"),
                (AgentId::Grok, "xAI key", "grok-mark"),
            ]
        } else {
            &[
                (AgentId::Claude, "Claude", "claude-mark"),
                (AgentId::Codex, "Codex", "codex-mark"),
                (AgentId::Grok, "Grok", "grok-mark"),
                (AgentId::Antigravity, "Antigravity", "antigravity-mark"),
            ]
        };
        let items = options
            .iter()
            .copied()
            .map(|(agent, label, glyph)| {
                item(
                    format!("{id}-{}", agent.as_str()),
                    glyph,
                    label,
                    false,
                    move |this, _, cx| this.add_connection(agent, ownership, cx),
                )
            })
            .collect();
        let trigger = cs::icon_label_button(id.clone(), "plus", "Add", false, busy, false);
        self.menu_button(id, trigger, busy, items, cx)
    }

    fn key_row(
        &self,
        row: &Value,
        index: usize,
        count: usize,
        first: bool,
        editable: bool,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let scope: &'static str = if row["owner"] == "workspace" {
            "workspace"
        } else {
            "personal"
        };
        let agent = row["agent"].as_str().unwrap_or("").to_owned();
        let id = row["connectionId"].as_str().unwrap_or("").to_owned();
        let title = self
            .account_label(&row["connectionId"])
            .unwrap_or_else(|| format!("{} key", key_provider(&agent)));
        let open = self
            .connections
            .selected
            .as_ref()
            .is_some_and(|selected| same_connection(selected, row));
        let trailing = editable.then(|| {
            let mut items = vec![];
            if index > 0 {
                items.push(item(
                    format!("cloud-key-up-{scope}-{id}"),
                    "alt-arrow-up",
                    "Move up",
                    false,
                    move |this, _, cx| this.move_connection(scope, index, true, cx),
                ));
            }
            if index + 1 < count {
                items.push(item(
                    format!("cloud-key-down-{scope}-{id}"),
                    "alt-arrow-down",
                    "Move down",
                    false,
                    move |this, _, cx| this.move_connection(scope, index, false, cx),
                ));
            }
            let edit = row.clone();
            items.push(item(
                format!("cloud-key-routing-{scope}-{id}"),
                "settings",
                "Models and gateway",
                false,
                move |this, _, cx| this.edit_routing(edit.clone(), cx),
            ));
            if let Some(agent) = parse_agent(&agent) {
                let replace = id.clone();
                let workspace = scope == "workspace";
                items.push(item(
                    format!("cloud-key-replace-{scope}-{id}"),
                    "key-minimalistic",
                    "Replace key",
                    false,
                    move |this, _, cx| {
                        let owner = this.owner.clone();
                        this.select_agent_target(agent, Some(replace.clone()), owner, cx);
                        this.agents.set_form_owner(if workspace {
                            ConnectionOwner::Shared
                        } else {
                            ConnectionOwner::Member
                        });
                    },
                ));
            }
            let remove = id.clone();
            items.push(item(
                format!("cloud-key-remove-{scope}-{id}"),
                "trash-bin-minimalistic",
                "Remove",
                true,
                move |this, _, cx| this.disconnect_connection(remove.clone(), cx),
            ));
            self.overflow_menu(
                SharedString::from(format!("cloud-key-more-{scope}-{id}")),
                format!("More for {title}").into(),
                busy,
                items,
                cx,
            )
        });
        let line = kit::row_item(
            first,
            Some(kit::icon_tile(glyph(&agent, false), 28.).into_any_element()),
            title,
            key_subtitle(row),
            trailing,
        );
        if !open {
            return line;
        }
        column()
            .child(line)
            .child(self.routing_editor(scope, busy, cx))
    }

    fn zuse_credits_row(first: bool) -> Div {
        kit::row_item(
            first,
            Some(kit::icon_tile("zuse-logo", 28.).into_any_element()),
            "Zuse credits",
            "When nothing above covers the model",
            Some(kit::pill("Always on", Tone::Neutral).into_any_element()),
        )
    }

    pub(super) fn workspace_connections(
        &self,
        form: Option<Div>,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let admin = self.connections.admin();
        let keys = self.key_rows("workspace");
        let mut body = column();
        for (index, row) in keys.iter().enumerate() {
            body = body.child(self.key_row(row, index, keys.len(), index == 0, admin, busy, cx));
        }
        if let Some(form) = form {
            body = body.child(form);
        }
        body = body.child(Self::zuse_credits_row(keys.is_empty()));
        kit::section(
            ConnectionOwner::Shared.label(),
            if admin {
                "Every member's chats use these after their own, top to bottom. Keys stay on the server."
            } else {
                "Every member's chats use these after their own. Owners and admins manage them."
            },
            Some(if admin {
                self.add_menu(ConnectionOwner::Shared, busy, cx)
            } else {
                row()
                    .items_center()
                    .gap(px(2.))
                    .child(kit::pill("View only", Tone::Neutral))
                    .child(kit::info_tip(
                        "Shared connections are view only",
                        "Owners and admins add, order and remove shared connections.",
                    ))
                    .into_any_element()
            }),
            body,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::prelude::v1::test;
    #[test]
    fn the_picker_lists_each_providers_models_once() {
        let context = json!({
            "agentCatalog": {"providers": [{"id": "claude-code", "name": "Claude Code",
                "models": [{"id": "claude-opus-5", "label": "Opus 5"}]}]},
            "providerAgentCatalogs": {"boxd": {"providers": [
                {"id": "claude-code", "name": "Claude Code", "models": [
                    {"id": "claude-opus-5", "label": "Opus 5"}, {"id": "claude-haiku-5", "label": ""}]},
                {"id": "codex", "name": "Codex", "models": [{"id": "gpt-5.5", "label": "GPT-5.5"}]},
                {"id": "grok", "name": "Grok", "models": []}]}}
        });
        let groups = model_groups(&context);
        assert_eq!(
            groups
                .iter()
                .map(|g| (g.provider.as_str(), g.models.len()))
                .collect::<Vec<_>>(),
            [("claude-code", 2), ("codex", 1)]
        );
        assert_eq!(model_label(&groups, "claude-haiku-5"), "Claude Haiku 5");
        assert_eq!(allowed_summary(&groups, &[]), "Every model");
        assert_eq!(allowed_summary(&groups, &["gpt-5.5".into()]), "GPT-5.5");
        assert_eq!(
            allowed_summary(&groups, &["gpt-5.5".into(), "custom".into()]),
            "GPT-5.5, Custom"
        );
        assert_eq!(
            allowed_summary(
                &groups,
                &["claude-opus-5".into(), "gpt-5.5".into(), "custom".into()]
            ),
            "Opus 5, GPT-5.5 +1"
        );
    }
    #[gpui::test]
    fn the_picker_offers_credit_models_the_policy_excludes(cx: &mut TestAppContext) {
        cx.update(crate::initialize);
        let window = cx.add_window(RepositoryPanel::new);
        let credits = |models: Value| json!({"providers": [{"id": "zuse", "name": "Zuse", "models": models}]});
        // `CLOUD_CONTEXT` lists only what the saved policy allows.
        let context = json!({"agentCatalog": credits(json!([{"id": "managed/a", "label": "A"}]))});
        let ids = |panel: &RepositoryPanel| -> Vec<String> {
            panel
                .connections
                .catalog
                .iter()
                .flat_map(|g| g.models.iter().map(|(id, _)| id.clone()))
                .collect()
        };
        window
            .update(cx, |panel, _, cx| {
                panel.bind_owner(Some(("alice".into(), Some("team".into()))), cx);
                panel.receive_connections("model-catalog", Ok(context.clone()), cx);
                // An older server sends no credit catalog: nothing changes.
                panel.receive_connections(
                    "model-policy",
                    Ok(json!({"revision": 1, "allowPersonalKeys": true, "allowedModels": ["managed/a"]})),
                    cx,
                );
                assert_eq!(ids(panel), ["managed/a"]);
                panel.receive_connections(
                    "model-policy",
                    Ok(json!({"revision": 1, "allowPersonalKeys": true,
                        "allowedModels": ["managed/a"],
                        "creditCatalog": credits(json!([
                            {"id": "managed/a", "label": "A"}, {"id": "managed/b", "label": "B"}]))})),
                    cx,
                );
                assert_eq!(ids(panel), ["managed/a", "managed/b"]);
                assert_eq!(model_label(&panel.connections.catalog, "managed/b"), "B");
                // Reloading the run-time catalog keeps the excluded model.
                panel.receive_connections("model-catalog", Ok(context.clone()), cx);
                assert_eq!(ids(panel), ["managed/a", "managed/b"]);
            })
            .unwrap();
    }
    #[gpui::test]
    fn picked_models_save_as_the_policy_list(cx: &mut TestAppContext) {
        cx.update(crate::initialize);
        let window = cx.add_window(RepositoryPanel::new);
        window
            .update(cx, |panel, _, cx| {
                panel.bind_owner(Some(("alice".into(), Some("team".into()))), cx);
                panel.connections.role = Some("owner".into());
                panel.connections.policy = Some(
                    json!({"revision": 3, "allowPersonalKeys": true, "allowedModels": ["gpt-5.5"]}),
                );
                panel.connections.allowed = vec!["gpt-5.5".into()];
                assert!(!panel.policy_dirty(cx));
                // Unchecking the last model never allows them all.
                panel.toggle_allowed_model("gpt-5.5", cx);
                assert!(panel.connections.no_models() && panel.policy_dirty(cx));
                panel.save_policy(cx);
                assert!(!panel.connections_busy());
                panel.toggle_allowed_model("claude-opus-5", cx);
                assert!(panel.policy_dirty(cx));
                panel.save_policy(cx);
            })
            .unwrap();
        window
            .update(cx, |panel, _, _| {
                assert_eq!(panel.connections.allowed, ["claude-opus-5"]);
                assert!(
                    panel
                        .pending
                        .values()
                        .any(|p| p.kind == "model-policy-update")
                );
            })
            .unwrap();
    }
    #[gpui::test]
    fn reordering_writes_scope_priorities_one_at_a_time(cx: &mut TestAppContext) {
        cx.update(crate::initialize);
        let window = cx.add_window(RepositoryPanel::new);
        window
            .update(cx, |panel, _, cx| {
                panel.bind_owner(Some(("alice".into(), Some("team".into()))), cx);
                panel.connections.preferences = Some(json!({"connections":[
                    {"connectionId":"p1","agent":"claude","owner":"personal","priority":0,"allowedModels":[],"endpoint":null,"protocol":null},
                    {"connectionId":"w1","agent":"claude","owner":"workspace","priority":0,"allowedModels":[],"endpoint":null,"protocol":null},
                    {"connectionId":"w2","agent":"codex","owner":"workspace","priority":1,"allowedModels":["gpt-x"],"endpoint":null,"protocol":null}
                ]}));
                panel.move_connection("workspace", 1, true, cx);
                let order: Vec<_> = panel.connections.preferences.as_ref().unwrap()["connections"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|row| row["connectionId"].as_str().unwrap().to_owned())
                    .collect();
                assert_eq!(order, ["p1", "w2", "w1"]);
                // Both rows change priority: one write now, one queued.
                let writes: Vec<_> = panel
                    .pending
                    .values()
                    .filter(|p| p.kind == "model-update")
                    .collect();
                assert_eq!(writes.len(), 1);
                assert_eq!(panel.connections.queue.len(), 1);
                let (&id, _) = panel
                    .pending
                    .iter()
                    .find(|(_, p)| p.kind == "model-update")
                    .unwrap();
                panel.receive(
                    id,
                    Ok(json!({"accountId":"alice","organizationId":"team","data":{"updated":true}})),
                    cx,
                );
                assert!(panel.connections.queue.is_empty());
                assert!(panel.pending.values().any(|p| p.kind == "model-update"));
            })
            .unwrap();
    }
}
