//! Agent accounts: who pays for a cloud chat's model, in order. Your own
//! connections run first, then the workspace's, then Zuse credits. Keys are
//! added through the connection form in `agents`; this orders them, edits
//! their routing and holds the workspace's model policy.
use super::form;
use super::presentation::MenuItem;
use super::*;
use crate::cloud_settings::kit::{self, Tone};
use std::collections::VecDeque;
use std::rc::Rc;
use zuse_protocol::cloud_computers::AgentId;
use zuse_protocol::cloud_connections::{ConnectionMethod, ConnectionScope, ConnectionState};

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
    /// Policy draft; saved through the unsaved bar.
    allow_personal: bool,
    allowed_models: Entity<TextInput>,
    /// Remaining priority writes for a reorder, one request at a time.
    queue: VecDeque<Value>,
    pub error: Option<String>,
}

impl ConnectionsView {
    pub fn new(window: &mut Window, cx: &mut Context<RepositoryPanel>) -> Self {
        let models = cx.new(|cx| TextInput::new("Every model the key can run", window, cx));
        let endpoint = cx.new(|cx| TextInput::new("https://gateway.example/v1", window, cx));
        let allowed_models = cx.new(|cx| TextInput::new("Every model", window, cx));
        for input in [&models, &endpoint, &allowed_models] {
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
            allowed_models,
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
        self.queue.clear();
        self.error = None;
        for input in [&self.models, &self.endpoint, &self.allowed_models] {
            input.update(cx, |input, cx| input.set_value(String::new(), cx));
        }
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
fn subscription_name(agent: AgentId) -> &'static str {
    match agent {
        AgentId::Claude => "Claude Code",
        AgentId::Codex => "Codex",
        AgentId::Grok => "SuperGrok",
    }
}
fn glyph(agent: &str, subscription: bool) -> &'static str {
    match agent {
        "claude" => "claude-mark",
        "codex" if subscription => "codex-mark",
        "codex" => "openai-mark",
        "grok" => "grok-mark",
        _ => "key-minimalistic",
    }
}
fn parse_agent(agent: &str) -> Option<AgentId> {
    match agent {
        "claude" => Some(AgentId::Claude),
        "codex" => Some(AgentId::Codex),
        "grok" => Some(AgentId::Grok),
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
            s::choice(
                SharedString::from(format!("{id}-{index}")),
                label,
                on,
            )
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
                // A missing role only hides admin actions.
                if kind != "model-role" {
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
                self.connections.allowed_models.update(cx, |input, cx| {
                    input.set_value(list_text(&data["allowedModels"]), cx)
                });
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
    pub(super) fn policy_dirty(&self, cx: &App) -> bool {
        let Some(policy) = &self.connections.policy else {
            return false;
        };
        self.connections.allow_personal != self.connections.saved_allow_personal()
            || model_list(&self.connections.allowed_models.read(cx).value(cx))
                != strings(&policy["allowedModels"])
    }
    fn reset_policy(&mut self, cx: &mut Context<Self>) {
        let Some(policy) = self.connections.policy.clone() else {
            return;
        };
        self.connections.allow_personal = policy["allowPersonalKeys"] != false;
        self.connections.allowed_models.update(cx, |input, cx| {
            input.set_value(list_text(&policy["allowedModels"]), cx)
        });
        cx.notify();
    }
    pub(super) fn save_policy(&mut self, cx: &mut Context<Self>) {
        let Some(policy) = &self.connections.policy else {
            return;
        };
        if !self.connections.admin() || self.connections_busy() {
            return;
        }
        let allowed = model_list(&self.connections.allowed_models.read(cx).value(cx));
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
        scope: ConnectionScope,
        cx: &mut Context<Self>,
    ) {
        let owner = self.owner.clone();
        self.select_agent_target(agent, None, owner, cx);
        self.agents.set_form_scope(scope);
        cx.notify();
    }

    fn add_menu(&self, scope: ConnectionScope, busy: bool, cx: &mut Context<Self>) -> AnyElement {
        let workspace = scope == ConnectionScope::Workspace;
        let id: SharedString = if workspace {
            "cloud-connections-add-workspace".into()
        } else {
            "cloud-connections-add-personal".into()
        };
        let options: [(AgentId, &'static str, &'static str); 3] = if workspace {
            [
                (AgentId::Claude, "Anthropic key", "claude-mark"),
                (AgentId::Codex, "OpenAI key", "openai-mark"),
                (AgentId::Grok, "xAI key", "grok-mark"),
            ]
        } else {
            [
                (AgentId::Claude, "Claude", "claude-mark"),
                (AgentId::Codex, "Codex", "codex-mark"),
                (AgentId::Grok, "Grok", "grok-mark"),
            ]
        };
        let items = options
            .into_iter()
            .map(|(agent, label, glyph)| {
                item(
                    format!("{id}-{}", agent.as_str()),
                    glyph,
                    label,
                    false,
                    move |this, _, cx| this.add_connection(agent, scope, cx),
                )
            })
            .collect();
        let trigger = cs::icon_label_button(id.clone(), "plus", "Add", false, busy, false);
        self.menu_button(id, trigger, busy, items, cx)
    }

    /// Subscriptions, then your keys in the order chats try them.
    fn personal_rows(&self, busy: bool, cx: &mut Context<Self>) -> (Div, usize) {
        let mut body = column();
        let mut count = 0;
        for connection in self.agents.connections().iter().filter(|c| {
            c.method != ConnectionMethod::ApiKey
                && c.owner_scope != Some(ConnectionScope::Workspace)
                && c.state != ConnectionState::Revoked
        }) {
            let agent = connection.agent;
            let id = connection.connection_id.clone();
            let title = subscription_name(agent).to_owned();
            let detail = match connection
                .account_label
                .as_deref()
                .map(str::trim)
                .filter(|label| !label.is_empty())
            {
                Some(label) => format!("Subscription · {label}"),
                None => "Subscription".to_owned(),
            };
            let pill = match connection.state {
                ConnectionState::Connected => kit::pill("Connected", Tone::Ready),
                ConnectionState::Pending => kit::pill("Verifying", Tone::Progress),
                ConnectionState::ReconnectRequired => kit::pill("Reconnect", Tone::Attention),
                ConnectionState::Error => kit::pill("Failed", Tone::Error),
                ConnectionState::Revoked => kit::pill("Disconnected", Tone::Neutral),
            };
            let reconnect = {
                let id = id.clone();
                item(
                    format!("cloud-subscription-reconnect-{id}"),
                    "refresh",
                    "Reconnect",
                    false,
                    move |this, _, cx| {
                        let owner = this.owner.clone();
                        this.select_agent_target(agent, Some(id.clone()), owner, cx);
                        this.agents.set_form_scope(ConnectionScope::Personal);
                    },
                )
            };
            let disconnect = {
                let id = id.clone();
                item(
                    format!("cloud-subscription-disconnect-{id}"),
                    "trash-bin-minimalistic",
                    "Disconnect",
                    true,
                    move |this, _, cx| this.disconnect_connection(id.clone(), cx),
                )
            };
            let menu = self.overflow_menu(
                SharedString::from(format!("cloud-subscription-more-{id}")),
                format!("More for {title}").into(),
                busy,
                vec![reconnect, disconnect],
                cx,
            );
            body = body.child(kit::row_item(
                count == 0,
                Some(kit::icon_tile(glyph(agent.as_str(), true), 28.).into_any_element()),
                title,
                detail,
                Some(row().gap(px(8.)).child(pill).child(menu).into_any_element()),
            ));
            count += 1;
        }
        let keys = self.key_rows("personal");
        for (index, row) in keys.iter().enumerate() {
            body = body.child(self.key_row(row, index, keys.len(), count == 0, true, busy, cx));
            count += 1;
        }
        (body, count)
    }

    #[allow(clippy::too_many_arguments)]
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
                        this.agents.set_form_scope(if workspace {
                            ConnectionScope::Workspace
                        } else {
                            ConnectionScope::Personal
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

    fn routing_editor(&self, scope: &str, busy: bool, cx: &mut Context<Self>) -> Div {
        let protocols = segmented(
            "cloud-routing-protocol",
            &[
                (None, "Provider default"),
                (Some("messages"), "Messages"),
                (Some("responses"), "Responses"),
                (Some("chat-completions"), "Chat completions"),
            ],
            self.connections.protocol,
            !busy,
            cx,
            |this, value, _| this.connections.protocol = value,
        );
        let field = |label: &'static str, tip: &'static str, input: &Entity<TextInput>| {
            column()
                .gap(px(6.))
                .child(kit::title_with_tip(label, tip))
                .child(form::line_field(input.clone()))
        };
        column()
            .gap(px(12.))
            .px(px(kit::INSET))
            .pb(px(kit::INSET))
            .pt(px(4.))
            .child(field(
                "Models",
                "Model IDs this connection serves, comma separated. Leave blank to serve every model the key can run.",
                &self.connections.models,
            ))
            .child(field(
                "Gateway",
                "Optional. The gateway receives this connection's own key, so use a dedicated one. HTTPS on port 443; private addresses and redirects are blocked.",
                &self.connections.endpoint,
            ))
            .child(
                row()
                    .items_center()
                    .gap(px(10.))
                    .child(div().flex_1().child(kit::title_with_tip(
                        "Protocol",
                        "What the gateway speaks. Provider default sends requests straight to the provider.",
                    )))
                    .child(protocols),
            )
            .when_some(self.connections.error.clone(), |v, error| {
                v.child(form::message(&error, true))
            })
            .child(
                row()
                    .justify_end()
                    .gap(px(6.))
                    .child(
                        kit::quiet_button(SharedString::from(format!("cloud-routing-cancel-{scope}")), "Cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.connections.selected = None;
                                this.connections.error = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        kit::primary_button(
                            SharedString::from(format!("cloud-routing-save-{scope}")),
                            if busy { "Saving…" } else { "Save" },
                            !busy,
                        )
                        .when(!busy, |b| {
                            b.on_click(cx.listener(|this, _, _, cx| this.save_routing(cx)))
                        }),
                    ),
            )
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

    pub(super) fn personal_connections(
        &self,
        form: Option<Div>,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let workspace = self.owner.as_ref().is_some_and(|o| o.1.is_some());
        let (mut body, count) = self.personal_rows(busy, cx);
        let loaded = self.connections.preferences.is_some() || !self.agents.connections().is_empty();
        if count == 0 && form.is_none() {
            body = body.child(kit::empty_state(
                "dither-key",
                if loaded {
                    "No connections yet"
                } else {
                    "Loading connections…"
                },
                if loaded {
                    "Sign in with a subscription or add an API key."
                } else {
                    ""
                },
                None,
            ));
        }
        if !workspace {
            body = body.child(Self::zuse_credits_row(false));
        }
        if workspace && !self.connections.saved_allow_personal() {
            body = body.child(
                div()
                    .px(px(kit::INSET))
                    .py(px(10.))
                    .border_t_1()
                    .border_color(kit::hairline())
                    .child(kit::help(
                        "This workspace runs chats on workspace connections. Your API keys are paused here; subscriptions still work.",
                    )),
            );
        }
        if let Some(form) = form {
            body = body.child(form);
        }
        kit::section(
            "Your connections",
            "Chats you start try these first, top to bottom. Subscriptions come before keys. Agents on this computer use their own sign-in under Providers.",
            Some(self.add_menu(ConnectionScope::Personal, busy, cx)),
            body,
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
            "Workspace connections",
            if admin {
                "Every member's chats use these after their own, top to bottom. Keys stay on the server."
            } else {
                "Every member's chats use these after their own. Owners and admins manage them."
            },
            Some(if admin {
                self.add_menu(ConnectionScope::Workspace, busy, cx)
            } else {
                row()
                    .items_center()
                    .gap(px(2.))
                    .child(kit::pill("View only", Tone::Neutral))
                    .child(kit::info_tip(
                        "Workspace connections are view only",
                        "Owners and admins add, order and remove workspace connections.",
                    ))
                    .into_any_element()
            }),
            body,
        )
    }

    pub(super) fn policy_section(&self, cx: &mut Context<Self>) -> Option<Div> {
        let policy = self.connections.policy.as_ref()?;
        let admin = self.connections.admin();
        let mut body = column();
        let personal_title = kit::title_with_tip(
            "Members can use their own API keys",
            "When off, every chat runs on workspace connections. Subscriptions stay personal.",
        );
        if admin {
            body = body
                .child(
                    s::row(true)
                        .flex_nowrap()
                        .child(div().flex_1().min_w_0().child(personal_title))
                        .child(
                            s::toggle(
                                "cloud-policy-personal-keys",
                                self.connections.allow_personal,
                                "Members can use their own API keys",
                            )
                            .tab_index(0)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.connections.allow_personal = !this.connections.allow_personal;
                                cx.notify();
                            })),
                        ),
                )
                .child(
                    s::row(false)
                        .flex_nowrap()
                        .child(div().w(px(200.)).flex_none().child(kit::title_with_tip(
                            "Allowed models",
                            "Applies to every connection, subscriptions included. Comma separated; leave blank to allow every model.",
                        )))
                        .child(form::line_field(self.connections.allowed_models.clone())),
                );
        } else {
            let allowed = strings(&policy["allowedModels"]);
            body = body
                .child(
                    s::row(true)
                        .flex_nowrap()
                        .child(div().flex_1().min_w_0().child(personal_title))
                        .child(if self.connections.saved_allow_personal() {
                            kit::pill("On", Tone::Ready)
                        } else {
                            kit::pill("Off", Tone::Neutral)
                        }),
                )
                .child(kit::row_item(
                    false,
                    None,
                    "Allowed models",
                    if allowed.is_empty() {
                        "Every model".to_owned()
                    } else {
                        allowed.join(", ")
                    },
                    None,
                ));
        }
        let busy = self.connections_busy();
        let bar = (admin && self.policy_dirty(cx)).then(|| {
            let reset = kit::reset_button("cloud-policy-reset", !busy).when(!busy, |b| {
                b.on_click(cx.listener(|this, _, _, cx| this.reset_policy(cx)))
            });
            let save = kit::primary_button(
                "cloud-policy-save",
                if busy { "Saving…" } else { "Save" },
                !busy,
            )
            .when(!busy, |b| {
                b.on_click(cx.listener(|this, _, _, cx| this.save_policy(cx)))
            });
            kit::unsaved_bar(self.viewport, reset, save).into_any_element()
        });
        Some(
            kit::section(
                "Workspace policy",
                if admin {
                    "Rules for every chat in this workspace."
                } else {
                    "Rules for every chat in this workspace, set by owners and admins."
                },
                None,
                body,
            )
            .when_some(bar, |v, bar| v.child(bar)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::prelude::v1::test;
    #[test]
    fn model_allowlists_preserve_namespaced_ids() {
        assert_eq!(
            model_list(" anthropic/claude, gpt-test\nclaude-test "),
            vec!["anthropic/claude", "gpt-test", "claude-test"]
        );
    }
    #[test]
    fn connection_subtitles_name_provider_route_and_models() {
        assert_eq!(
            key_subtitle(&json!({"agent":"claude","owner":"personal","allowedModels":[]})),
            "Anthropic API key · Every model"
        );
        assert_eq!(
            key_subtitle(
                &json!({"agent":"codex","owner":"workspace","allowedModels":["a","b","c"]})
            ),
            "OpenAI API key · 3 models"
        );
        assert_eq!(
            key_subtitle(
                &json!({"agent":"custom-acme","owner":"workspace","endpoint":"https://gw.example/v1","allowedModels":["gpt-x"]})
            ),
            "Custom endpoint via gw.example · gpt-x"
        );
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
