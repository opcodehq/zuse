//! Connection setup shared by native and web. Secrets are cleared after submission.
use super::agent_login_binding::Binding;
use super::form;
use super::presentation::MenuItem;
use super::*;
use crate::cloud_settings::kit;
use crate::cloud_settings::kit::Tone;
use crate::onboarding::look;
use crate::tooltip::TooltipExt as _;
use zuse_protocol::{cloud_computers::AgentId, cloud_connections::*};

mod dialog;

pub(super) struct AgentView {
    connections: Vec<AgentConnection>,
    edit: Option<(AgentId, ConnectionMethod)>,
    credential_owner: ConnectionOwner,
    /// Which section the open form adds to: your connections or the
    /// workspace's (API keys only).
    pub(super) form_owner: ConnectionOwner,
    operation: Option<LoginOperation>,
    selection: Option<Binding>,
    managed_connection: Option<String>,
    supports_reconnect: bool,
    supports_reconfigure: bool,
    recovery_target: Option<(Owner, String, String)>,
    recovery_open: bool,
    login_binding: Option<Binding>,
    secret: Entity<TextInput>,
    pub error: Option<String>,
    pub poll: Option<Task<()>>,
    polls: u32,
    /// Connections hidden while their disconnect is in flight, so the row
    /// leaves at once and only returns if the server refuses.
    disconnecting: BTreeSet<String>,
    /// The idempotency key of a sign-in cancelled before its code arrived;
    /// the late reply is cancelled instead of reopening the row.
    abandoned: Option<String>,
    /// The device code was just copied: the copy button shows a check.
    copied: Option<Task<()>>,
    /// The agent whose sign-in just finished in the dialog, which shows it
    /// connected until dismissed.
    connected: Option<AgentId>,
    _submit: Subscription,
}
impl AgentView {
    pub(super) fn connections(&self) -> &[AgentConnection] {
        &self.connections
    }
    /// Sets which section the open form adds to. A workspace form only
    /// takes API keys, owned by the workspace.
    pub(super) fn set_form_owner(&mut self, scope: ConnectionOwner) {
        self.form_owner = scope;
        if scope == ConnectionOwner::Shared {
            if let Some((agent, _)) = self.edit {
                if self
                    .selection
                    .as_ref()
                    .is_none_or(|binding| binding.connection.is_none())
                {
                    self.edit = Some((agent, ConnectionMethod::ApiKey));
                }
            }
            self.credential_owner = ConnectionOwner::Shared;
        } else if self
            .edit
            .is_some_and(|(_, method)| method == ConnectionMethod::ApiKey)
            && self
                .selection
                .as_ref()
                .is_none_or(|binding| binding.connection.is_none())
        {
            self.credential_owner = ConnectionOwner::Member;
        }
    }
    /// Any connection the guide can treat as a usable coding agent.
    pub(super) fn any_connected(&self) -> bool {
        self.connections
            .iter()
            .any(|c| c.state == zuse_protocol::cloud_connections::ConnectionState::Connected)
    }
    /// Connected subscriptions and a key count for the Overview, e.g.
    /// "Claude Code, Codex, 3 API keys".
    pub(super) fn connected_summary(&self) -> Vec<String> {
        let connected = || {
            self.connections
                .iter()
                .filter(|c| c.state == ConnectionState::Connected)
        };
        let mut parts: Vec<String> = vec![];
        for c in connected().filter(|c| c.method != ConnectionMethod::ApiKey) {
            let name = match c.agent {
                AgentId::Claude => "Claude Code",
                AgentId::Codex => "Codex",
                AgentId::Grok => "SuperGrok",
                AgentId::Antigravity => "Antigravity",
            };
            if !parts.iter().any(|p| p == name) {
                parts.push(name.to_owned());
            }
        }
        match connected()
            .filter(|c| c.method == ConnectionMethod::ApiKey)
            .count()
        {
            0 => {}
            1 => parts.push("1 API key".into()),
            n => parts.push(format!("{n} API keys")),
        }
        parts
    }
    pub fn new(window: &mut Window, cx: &mut Context<RepositoryPanel>) -> Self {
        let secret = cx.new(|cx| TextInput::password("Paste your credential", window, cx));
        cx.observe(&secret, |_, _, cx| cx.notify()).detach();
        let submit = cx.subscribe(&secret, |this, _, _: &crate::input::Submitted, cx| {
            this.submit_agent(cx)
        });
        Self {
            connections: vec![],
            edit: None,
            credential_owner: ConnectionOwner::Member,
            form_owner: ConnectionOwner::Member,
            operation: None,
            selection: None,
            managed_connection: None,
            supports_reconnect: false,
            supports_reconfigure: false,
            recovery_target: None,
            recovery_open: false,
            login_binding: None,
            secret,
            error: None,
            poll: None,
            polls: 0,
            disconnecting: BTreeSet::new(),
            abandoned: None,
            copied: None,
            connected: None,
            _submit: submit,
        }
    }
    pub fn reset(&mut self, cx: &mut Context<RepositoryPanel>) {
        self.connections.clear();
        self.edit = None;
        self.credential_owner = ConnectionOwner::Member;
        self.form_owner = ConnectionOwner::Member;
        self.operation = None;
        self.selection = None;
        self.managed_connection = None;
        self.supports_reconnect = false;
        self.supports_reconfigure = false;
        self.recovery_target = None;
        self.recovery_open = false;
        self.login_binding = None;
        self.error = None;
        self.poll = None;
        self.polls = 0;
        self.disconnecting.clear();
        self.abandoned = None;
        self.copied = None;
        self.connected = None;
        self.secret
            .update(cx, |input, cx| input.set_value(String::new(), cx));
    }
}
impl AgentView {
    /// Closes the inline connect form without touching any sign-in state.
    fn close_edit(&mut self, cx: &mut Context<RepositoryPanel>) {
        self.edit = None;
        self.selection = None;
        self.managed_connection = None;
        self.recovery_open = false;
        self.recovery_target = None;
        self.copied = None;
        self.secret
            .update(cx, |input, cx| input.set_value(String::new(), cx));
    }
    /// Optimistically records a finished sign-in as a connected account.
    fn mark_connected(&mut self, operation: &LoginOperation) {
        if let Some(row) = self
            .connections
            .iter_mut()
            .find(|c| c.connection_id == operation.connection_id)
        {
            row.state = ConnectionState::Connected;
            row.error_code = None;
            return;
        }
        let method = self
            .edit
            .filter(|(agent, _)| *agent == operation.agent)
            .map(|(_, method)| method)
            .or(ConnectionMethod::login_for(operation.agent))
            .unwrap_or(ConnectionMethod::DeviceCode);
        self.connections.push(AgentConnection {
            connection_id: operation.connection_id.clone(),
            agent: operation.agent,
            method,
            state: ConnectionState::Connected,
            account_label: None,
            expires_at: None,
            version: 0,
            error_code: None,
            credential_update: None,
            credential_update_key: None,
            owner: None,
        });
    }
    /// A request failed: undo what the row showed optimistically.
    pub(super) fn request_failed(&mut self, kind: &str) {
        match kind {
            "agent-disconnect" => self.disconnecting.clear(),
            "agent-login" if self.abandoned.take().is_some() => {
                self.login_binding = None;
                self.operation = None;
            }
            _ => {}
        }
    }
}
impl RepositoryPanel {
    pub(crate) fn focus_agent_connection(
        &mut self,
        owner: Owner,
        agent: String,
        connection: String,
        cx: &mut Context<Self>,
    ) {
        if self.owner.as_ref() != Some(&owner) {
            self.agents.error = Some(
                "The account changed. Reopen this computer before reconnecting its coding agent."
                    .into(),
            );
            cx.notify();
            return;
        }
        self.agents.recovery_open = true;
        self.agents.recovery_target = Some((owner, agent, connection));
        self.notice = Some("Checking this task's selected coding agent…".into());
        if !self
            .pending
            .values()
            .any(|request| request.kind == "agents")
        {
            self.call("agents", methods::CLOUD_AGENT_CONNECTIONS, json!({}), cx);
        }
        cx.notify();
    }
    pub(super) fn agent_recovery_open(&self) -> bool {
        self.agents.recovery_open
    }
    fn apply_agent_recovery(&mut self, cx: &mut Context<Self>) {
        let Some((owner, agent, id)) = self.agents.recovery_target.take() else {
            return;
        };
        let selection = super::agent_recovery::selected(
            self.owner.as_ref(),
            &owner,
            &agent,
            &id,
            &self.agents.connections,
        )
        .cloned();
        self.notice = None;
        match selection {
            Ok(connection) => self.select_agent_target(
                connection.agent,
                Some(connection.connection_id),
                Some(owner),
                cx,
            ),
            Err(message) => {
                if !self.unfinished_agent_login() {
                    self.agents.edit = None;
                    self.agents.selection = None;
                    self.agents.managed_connection = None;
                }
                self.agents.error = Some(message.into());
                cx.notify();
            }
        }
    }
    pub fn set_account_feed_live(&mut self, live: bool, cx: &mut Context<Self>) {
        let was = std::mem::replace(&mut self.account_feed_live, live);
        if live {
            self.agents.poll = None;
            self.github_poll = None;
            self.image.stop_polling();
            self.machine.stop_polling();
            // Hints sent while disconnected were missed: read once now.
            if !was && self.loaded {
                self.machine_image_changed(cx);
            }
        } else {
            self.schedule_agent_poll(cx);
            if was {
                self.schedule_image_poll(cx);
                self.schedule_machine_poll(cx);
            }
        }
    }
    /// A build, image or recipe changed on the server (`machine-image` hint).
    fn machine_image_changed(&mut self, cx: &mut Context<Self>) {
        self.refresh_image(cx);
        if !self.pending.values().any(|p| p.kind.starts_with("machine")) {
            self.load_machine(cx);
        }
    }
    pub fn account_event(&mut self, kind: &str, resource: &str, cx: &mut Context<Self>) {
        match kind {
            "authentication" => {
                if self.agents.login_binding.is_some()
                    && self.agents.operation.is_none()
                    && !self.pending.values().any(|p| p.kind == "agents")
                {
                    self.call("agents", methods::CLOUD_AGENT_CONNECTIONS, json!({}), cx);
                }
                if let Some(id) = self
                    .agents
                    .operation
                    .as_ref()
                    .filter(|operation| operation.operation_id == resource)
                    .map(|operation| operation.operation_id.clone())
                {
                    if !self
                        .pending
                        .values()
                        .any(|pending| pending.kind == "agent-operation")
                    {
                        self.call(
                            "agent-operation",
                            methods::CLOUD_AGENT_LOGIN_STATUS,
                            json!({"operationId":id}),
                            cx,
                        );
                    }
                }
            }
            "connection" => {
                if !self
                    .pending
                    .values()
                    .any(|pending| pending.kind == "agents")
                {
                    self.call("agents", methods::CLOUD_AGENT_CONNECTIONS, json!({}), cx);
                }
            }
            "github" => {
                if self.github_operation.as_ref().is_some_and(|operation| {
                    !matches!(
                        operation["state"].as_str(),
                        Some("complete" | "cancelled" | "failed" | "expired")
                    )
                }) {
                    if !self
                        .pending
                        .values()
                        .any(|pending| pending.kind == "github-status")
                    {
                        self.github_action("github-status", "status", None, cx);
                    }
                } else if !self
                    .pending
                    .values()
                    .any(|pending| pending.kind == "github")
                {
                    self.call("github", methods::CLOUD_GITHUB, json!({}), cx);
                }
            }
            "environment" => self.environment_event(resource, cx),
            "machine-image" if self.loaded => self.machine_image_changed(cx),
            _ => {}
        }
    }
    pub(super) fn receive_agents(&mut self, kind: &str, data: Value, cx: &mut Context<Self>) {
        self.agents.error = None;
        match kind {
            "agents" => {
                match serde_json::from_value::<Vec<AgentConnection>>(data["connections"].clone()) {
                    Ok(connections) => {
                        // A hidden row stays hidden until the server agrees
                        // it is gone; a stale reply can't bring it back.
                        self.agents.disconnecting.retain(|id| {
                            connections.iter().any(|c| {
                                &c.connection_id == id && c.state != ConnectionState::Revoked
                            })
                        });
                        let changed = connection_states(&self.agents.connections)
                            != connection_states(&connections);
                        self.agents.connections = connections;
                        if changed {
                            // Connecting or disconnecting an agent changes
                            // which models the policy picker can offer.
                            self.invalidate_model_catalog(cx);
                        }
                        self.agents.supports_reconnect = data["supportsDeviceReconnect"] == true;
                        self.agents.supports_reconfigure =
                            data["supportsCredentialReconfiguration"] == true;
                        self.apply_agent_recovery(cx);
                        let proposal = self
                            .owner
                            .as_ref()
                            .zip(self.agents.login_binding.as_ref())
                            .and_then(|(owner, binding)| {
                                self.agents
                                    .connections
                                    .iter()
                                    .find(|row| {
                                        binding.matches(
                                            owner,
                                            row.agent.as_str(),
                                            Some(&row.connection_id),
                                        ) && row.credential_update_key.as_deref()
                                            == Some(binding.idempotency_key.as_str())
                                    })
                                    .and_then(|row| row.credential_update.clone())
                            })
                            .filter(|operation| {
                                self.agents.operation.as_ref().is_none_or(|current| {
                                    current.operation_id != operation.operation_id
                                        || current.state != operation.state
                                })
                            });
                        if let Some(operation) = proposal {
                            self.receive_agents(
                                "agent-login",
                                serde_json::to_value(operation).unwrap_or(Value::Null),
                                cx,
                            );
                        }
                    }
                    Err(_) => {
                        self.agents.error = Some(
                            "Agent connections could not be verified. Refresh to retry.".into(),
                        )
                    }
                }
            }
            "agent-configure" => match serde_json::from_value::<AgentConnection>(data) {
                Ok(connection) => {
                    let proposal = connection.credential_update.clone();
                    if proposal.is_some()
                        && !self
                            .owner
                            .as_ref()
                            .zip(self.agents.login_binding.as_ref())
                            .is_some_and(|(owner, binding)| {
                                binding.matches(
                                    owner,
                                    connection.agent.as_str(),
                                    Some(&connection.connection_id),
                                ) && connection.credential_update_key.as_deref()
                                    == Some(binding.idempotency_key.as_str())
                                    && self.agents.edit
                                        == Some((connection.agent, connection.method))
                            })
                    {
                        self.agents.error=Some("Credential verification did not match the selected connection. Refresh before continuing.".into());
                        cx.notify();
                        return;
                    }
                    self.agents
                        .connections
                        .retain(|c| c.connection_id != connection.connection_id);
                    self.agents.connections.push(connection);
                    if let Some(operation) = proposal {
                        self.receive_agents(
                            "agent-login",
                            serde_json::to_value(operation).unwrap_or(Value::Null),
                            cx,
                        );
                    } else {
                        if let Some((agent, _)) = self.agents.edit
                            && self.agents.form_owner != ConnectionOwner::Shared
                        {
                            self.agents.connected = Some(agent);
                        }
                        self.agents.edit = None;
                        self.agents.login_binding = None;
                        // A new key joins the connection order.
                        self.call(
                            "model-preferences",
                            methods::CLOUD_MODEL_PREFERENCES,
                            json!({}),
                            cx,
                        );
                    }
                    self.agents.polls = 0;
                }
                Err(_) => {
                    self.agents.error = Some(
                        "The connection result could not be verified. Refresh before retrying."
                            .into(),
                    )
                }
            },
            "agent-login" | "agent-operation" | "agent-cancel" | "agent-code" => {
                match serde_json::from_value::<LoginOperation>(data) {
                    Ok(operation) => {
                        let accepted = self
                            .owner
                            .as_ref()
                            .zip(self.agents.login_binding.as_mut())
                            .is_some_and(|(owner, binding)| {
                                if kind == "agent-login" {
                                    binding.accept(
                                        owner,
                                        operation.agent.as_str(),
                                        &operation.connection_id,
                                        &operation.operation_id,
                                    )
                                } else {
                                    binding.accept_update(
                                        owner,
                                        operation.agent.as_str(),
                                        &operation.connection_id,
                                        &operation.operation_id,
                                    )
                                }
                            });
                        if !accepted {
                            if kind != "agent-login" {
                                return;
                            }
                            self.agents.error=Some("Sign-in response did not match the selected account and connection. Refresh before continuing.".into());
                            cx.notify();
                            return;
                        }
                        if self.agents.operation.as_ref().is_some_and(|current| {
                            current.operation_id == operation.operation_id
                                && !matches!(
                                    current.state,
                                    LoginState::Queued | LoginState::Authorizing
                                )
                        }) && matches!(
                            operation.state,
                            LoginState::Queued | LoginState::Authorizing
                        ) {
                            return;
                        }
                        if kind == "agent-login"
                            && self.agents.abandoned.is_some()
                            && self.agents.abandoned.as_deref()
                                == self
                                    .agents
                                    .login_binding
                                    .as_ref()
                                    .map(|b| b.idempotency_key.as_str())
                        {
                            // Cancelled before the code arrived: cancel it
                            // on the server too and keep the row closed.
                            self.agents.abandoned = None;
                            let mut operation = operation;
                            if matches!(
                                operation.state,
                                LoginState::Queued | LoginState::Authorizing
                            ) {
                                self.call(
                                    "agent-cancel",
                                    methods::CLOUD_AGENT_LOGIN_CANCEL,
                                    json!({"operationId":operation.operation_id}),
                                    cx,
                                );
                                operation.state = LoginState::Cancelled;
                            }
                            self.agents.operation = Some(operation);
                            cx.notify();
                            return;
                        }
                        if kind == "agent-login" {
                            if self.agents.edit.is_some_and(|(agent, method)| {
                                agent == operation.agent && method.interactive()
                            }) {
                                self.agents.selection = self.agents.login_binding.clone();
                                self.agents.managed_connection =
                                    Some(operation.connection_id.clone());
                            }
                            self.agents.polls = 0;
                        }
                        if operation.state == LoginState::Connected {
                            self.call("agents", methods::CLOUD_AGENT_CONNECTIONS, json!({}), cx);
                            // Show it connected now; the reload fills in
                            // the account name.
                            self.agents.mark_connected(&operation);
                            if self
                                .agents
                                .edit
                                .is_some_and(|(agent, _)| agent == operation.agent)
                            {
                                if self.agents.form_owner != ConnectionOwner::Shared {
                                    self.agents.connected = Some(operation.agent);
                                }
                                self.agents.close_edit(cx);
                            }
                        }
                        self.agents.operation = Some(operation);
                    }
                    Err(_) => {
                        self.agents.error = Some(
                            "The sign-in result could not be verified. Refresh before retrying."
                                .into(),
                        )
                    }
                }
            }
            "agent-disconnect" => {
                self.call("agents", methods::CLOUD_AGENT_CONNECTIONS, json!({}), cx);
                self.call(
                    "model-preferences",
                    methods::CLOUD_MODEL_PREFERENCES,
                    json!({}),
                    cx,
                );
            }
            _ => {}
        }
        self.schedule_agent_poll(cx);
        cx.notify();
    }
    fn schedule_agent_poll(&mut self, cx: &mut Context<Self>) {
        if self.account_feed_live {
            return;
        }
        let login = self
            .agents
            .operation
            .as_ref()
            .is_some_and(|o| matches!(o.state, LoginState::Queued | LoginState::Authorizing));
        let verification = self
            .agents
            .connections
            .iter()
            .any(|c| c.state == ConnectionState::Pending);
        if (!login && !verification)
            || self.agents.polls >= 450
            || self.agents.poll.is_some()
            || self.agents.error.is_some()
        {
            return;
        }
        self.agents.poll = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(2))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.agents.poll = None;
                this.agents.polls += 1;
                if let Some(id) = this
                    .agents
                    .operation
                    .as_ref()
                    .filter(|o| matches!(o.state, LoginState::Queued | LoginState::Authorizing))
                    .map(|o| o.operation_id.clone())
                {
                    this.call(
                        "agent-operation",
                        methods::CLOUD_AGENT_LOGIN_STATUS,
                        json!({"operationId":id}),
                        cx,
                    );
                } else if this
                    .agents
                    .connections
                    .iter()
                    .any(|c| c.state == ConnectionState::Pending)
                {
                    this.call("agents", methods::CLOUD_AGENT_CONNECTIONS, json!({}), cx);
                }
            });
        }));
    }
    fn unfinished_agent_login(&self) -> bool {
        self.agents.login_binding.is_some()
            && self
                .agents
                .operation
                .as_ref()
                .is_none_or(|op| matches!(op.state, LoginState::Queued | LoginState::Authorizing))
    }
    pub(super) fn select_agent_target(
        &mut self,
        agent: AgentId,
        connection: Option<String>,
        expected_owner: Option<Owner>,
        cx: &mut Context<Self>,
    ) {
        let Some(owner) = self
            .owner
            .clone()
            .filter(|owner| Some(owner) == expected_owner.as_ref())
        else {
            return;
        };
        if self.unfinished_agent_login()
            && self.agents.login_binding.as_ref().is_some_and(|binding| {
                !binding.matches(&owner, agent.as_str(), connection.as_deref())
            })
        {
            self.agents.error = Some(
                "Finish or cancel the existing sign-in before starting another account connection."
                    .into(),
            );
            cx.notify();
            return;
        }
        let method = connection
            .as_ref()
            .and_then(|id| {
                self.agents
                    .connections
                    .iter()
                    .find(|c| {
                        &c.connection_id == id
                            && c.agent == agent
                            && c.state != ConnectionState::Revoked
                    })
                    .map(|c| c.method)
            })
            .unwrap_or_else(|| sign_in_method(agent));
        if connection.as_ref().is_some_and(|id| {
            !self.agents.connections.iter().any(|c| {
                &c.connection_id == id
                    && c.agent == agent
                    && c.method == method
                    && c.state != ConnectionState::Revoked
            })
        }) && !self.unfinished_agent_login()
        {
            self.agents.error=Some("This connection is no longer available in the selected account. Refresh to continue.".into());
            cx.notify();
            return;
        }
        if !self.unfinished_agent_login() {
            self.agents.operation = None;
            self.agents.login_binding = None;
        }
        self.agents.credential_owner = connection
            .as_ref()
            .and_then(|id| {
                self.agents
                    .connections
                    .iter()
                    .find(|c| &c.connection_id == id)
            })
            .and_then(|c| c.owner)
            .unwrap_or(if method == ConnectionMethod::ApiKey && owner.1.is_some() {
                ConnectionOwner::Shared
            } else {
                ConnectionOwner::Member
            });
        self.agents.managed_connection = connection.clone();
        self.agents.selection = Some(
            self.agents
                .login_binding
                .as_ref()
                .filter(|binding| {
                    self.unfinished_agent_login()
                        && binding.matches(&owner, agent.as_str(), connection.as_deref())
                })
                .cloned()
                .unwrap_or_else(|| Binding {
                    owner,
                    agent: agent.as_str().into(),
                    connection,
                    idempotency_key: uuid::Uuid::new_v4().to_string(),
                    operation: None,
                }),
        );
        self.agents.edit = Some((agent, method));
        self.agents.connected = None;
        self.agents
            .secret
            .update(cx, |input, cx| input.set_value(String::new(), cx));
        self.agents.error = None;
        cx.notify();
    }
    fn submit_agent(&mut self, cx: &mut Context<Self>) {
        let Some((agent, method)) = self.agents.edit else {
            return;
        };
        if self
            .pending
            .values()
            .any(|p| matches!(p.kind, "agent-configure" | "agent-login"))
        {
            return;
        }
        self.agents.error = None;
        if method == ConnectionMethod::GoogleSignIn && self.send_agent_login_code(agent, cx) {
            return;
        }
        if method.interactive() {
            let Some(owner) = self.owner.as_ref() else {
                return;
            };
            let Some(binding) = self.agents.selection.clone() else {
                return;
            };
            if !binding.can_submit(self.agents.supports_reconnect) {
                self.agents.error=Some("This server needs an update before an existing connection can be reauthorized safely. Add another account creates a separate connection.".into());
                cx.notify();
                return;
            }
            if self.unfinished_agent_login()
                && self.agents.login_binding.as_ref().is_some_and(|pending| {
                    !pending.matches(owner, agent.as_str(), binding.connection.as_deref())
                })
            {
                self.agents.error = Some(
                    "Finish or cancel the existing sign-in before reconnecting another account."
                        .into(),
                );
                cx.notify();
                return;
            }
            let existing = self
                .agents
                .operation
                .as_ref()
                .filter(|o| {
                    o.agent == agent
                        && matches!(o.state, LoginState::Queued | LoginState::Authorizing)
                })
                .cloned();
            if existing.is_some() {
                cx.notify();
                return;
            }
            let connection = match binding.request_connection(
                owner,
                agent.as_str(),
                self.agents.connections.iter().map(|c| {
                    (
                        c.connection_id.as_str(),
                        c.agent.as_str(),
                        c.method.as_str(),
                    )
                }),
            ) {
                Ok(id) => id.map(str::to_owned),
                Err(message) => {
                    self.agents.error = Some(message.into());
                    cx.notify();
                    return;
                }
            };
            self.agents.login_binding = Some(binding.clone());
            self.agents.operation = None;
            self.call("agent-login",methods::CLOUD_AGENT_LOGIN,json!({"agent":agent,"connectionId":connection,"connectionScope":self.agents.credential_owner,"idempotencyKey":binding.idempotency_key}),cx);
        } else {
            let secret = method.normalize_secret(agent, &self.agents.secret.read(cx).value(cx));
            if secret.trim().is_empty() {
                return;
            }
            let Some(owner) = self.owner.as_ref() else {
                return;
            };
            let Some(binding) = self.agents.selection.clone() else {
                return;
            };
            if !binding.can_submit(self.agents.supports_reconfigure) {
                self.agents.error=Some("This server needs an update before this existing credential can be replaced safely.".into());
                cx.notify();
                return;
            }
            if self.unfinished_agent_login() {
                self.agents.error=Some("Verification may already be in progress. Refresh its status before submitting another credential.".into());
                cx.notify();
                return;
            }
            let mut binding = binding;
            if self
                .agents
                .operation
                .as_ref()
                .is_some_and(|op| !matches!(op.state, LoginState::Queued | LoginState::Authorizing))
            {
                binding.idempotency_key = uuid::Uuid::new_v4().to_string();
                binding.operation = None;
                self.agents.selection = Some(binding.clone());
            }
            let connection = match binding.request_configuration(
                owner,
                agent.as_str(),
                method.as_str(),
                self.agents
                    .connections
                    .iter()
                    .filter(|c| c.state != ConnectionState::Revoked)
                    .map(|c| {
                        (
                            c.connection_id.as_str(),
                            c.agent.as_str(),
                            c.method.as_str(),
                        )
                    }),
            ) {
                Ok(id) => id.map(str::to_owned),
                Err(message) => {
                    self.agents.error = Some(message.into());
                    cx.notify();
                    return;
                }
            };
            self.agents.login_binding = connection.as_ref().map(|_| binding.clone());
            self.agents.operation = None;
            self.call("agent-configure",methods::CLOUD_AGENT_CONFIGURE,
                json!({"agent":agent,"method":method,"secret":secret,"connectionId":connection,"connectionScope":self.agents.credential_owner,"idempotencyKey":binding.idempotency_key}),cx);
            self.agents
                .secret
                .update(cx, |input, cx| input.set_value(String::new(), cx));
        }
        cx.notify();
    }
}

/// The cloud coding agents, in the order the page lists them.
const AGENTS: [AgentId; 4] = [
    AgentId::Claude,
    AgentId::Codex,
    AgentId::Grok,
    AgentId::Antigravity,
];

fn agent_name(agent: AgentId) -> &'static str {
    match agent {
        AgentId::Claude => "Claude",
        AgentId::Codex => "Codex",
        AgentId::Grok => "Grok",
        AgentId::Antigravity => "Antigravity",
    }
}

/// How a new subscription connection signs in: Claude pastes a setup token,
/// Antigravity signs in with Google, the others use a device code.
fn sign_in_method(agent: AgentId) -> ConnectionMethod {
    ConnectionMethod::login_for(agent).unwrap_or(ConnectionMethod::SetupToken)
}

/// Whether the agent also takes an API key (Antigravity runs only on the
/// person's own Google sign-in).
fn takes_api_key(agent: AgentId) -> bool {
    ConnectionMethod::ApiKey.supported(agent)
}

/// The Codex mark keeps its gradient: gpui's SVG element paints one colour,
/// so it renders as an image.
fn codex_mark() -> &'static std::sync::Arc<Image> {
    static IMAGE: std::sync::OnceLock<std::sync::Arc<Image>> = std::sync::OnceLock::new();
    IMAGE.get_or_init(|| {
        let svg = include_str!("../../../ui/assets/icons/codex-mark.svg")
            .replace("fill=\"currentColor\"", "fill=\"url(#codex-gradient)\"")
            .replace("<path", "<defs><linearGradient id=\"codex-gradient\" x1=\"0\" y1=\"0\" x2=\"0\" y2=\"1\"><stop stop-color=\"#b9adff\"/><stop offset=\"0.5\" stop-color=\"#8094ff\"/><stop offset=\"1\" stop-color=\"#453cf5\"/></linearGradient></defs><path");
        std::sync::Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()))
    })
}

/// Row avatar size, and the indent that lines nested content up with names.
const TILE: f32 = 26.;
const NESTED: f32 = s::ROW_PAD_X + TILE + s::ROW_GAP;

/// The agent's own mark in a round avatar, like account avatars elsewhere.
fn agent_tile(agent: AgentId) -> Div {
    div()
        .flex_none()
        .size(px(TILE))
        .rounded_full()
        .bg(s::frame_bg())
        .flex()
        .items_center()
        .justify_center()
        .child(agent_mark(agent))
}

/// The agent's own mark.
fn agent_mark(agent: AgentId) -> AnyElement {
    match agent {
        AgentId::Codex => img(codex_mark().clone())
            .size(px(14.))
            .flex_none()
            .into_any_element(),
        AgentId::Claude => icon("claude-mark")
            .size(px(14.))
            .text_color(gpui::rgb(0xD97757))
            .into_any_element(),
        AgentId::Grok => icon("grok-mark")
            .size(px(14.))
            .text_color(palette::rgb(TEXT))
            .into_any_element(),
        AgentId::Antigravity => icon("antigravity-mark")
            .size(px(14.))
            .text_color(palette::rgb(TEXT))
            .into_any_element(),
    }
}

/// What an account is called: its label, else how it signed in.
/// An account row's text. In an organization workspace it also says whose
/// it is: "You" for the member's own, "Shared with workspace" otherwise.
fn owned_account_name(connection: &AgentConnection, workspace: bool) -> String {
    let name = account_name(connection);
    if !workspace {
        return name;
    }
    let owner = connection.owner.unwrap_or(ConnectionOwner::Member);
    format!("{name} · {}", owner.label())
}

fn account_name(connection: &AgentConnection) -> String {
    connection
        .account_label
        .clone()
        .filter(|label| !label.trim().is_empty())
        .unwrap_or_else(|| {
            match connection.method {
                ConnectionMethod::ApiKey => "API key",
                ConnectionMethod::SetupToken => "Setup token",
                ConnectionMethod::DeviceCode | ConnectionMethod::GoogleSignIn => "Signed in",
            }
            .into()
        })
}

fn mini_spinner(id: impl Into<ElementId>) -> AnyElement {
    icon("loading")
        .size(px(12.))
        .text_color(palette::rgb(MUTED))
        .with_animation(
            id,
            Animation::new(std::time::Duration::from_millis(1000)).repeat(),
            |svg, t| svg.with_transformation(Transformation::rotate(percentage(t))),
        )
        .into_any_element()
}

fn quiet_text(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(11.))
        .line_height(px(16.))
        .text_color(palette::rgb(MUTED))
        .child(text.into())
}

/// A connection's status, on the right of its row. Revoked shows nothing.
fn connection_status(id: &str, state: ConnectionState) -> Option<Div> {
    let (dot, label): (Option<Hsla>, &str) = match state {
        ConnectionState::Connected => (
            Some(palette::tone(
                hsla(133.9 / 360., 0.606, 0.488, 1.),
                hsla(131.4 / 360., 0.734, 0.31, 1.),
            )),
            "Connected",
        ),
        ConnectionState::Pending => (None, "Verifying"),
        ConnectionState::ReconnectRequired => (
            Some(palette::tone(
                hsla(32. / 360., 0.92, 0.6, 1.),
                hsla(26. / 360., 0.9, 0.42, 1.),
            )),
            "Signed out",
        ),
        ConnectionState::Error => (Some(s::destructive_text()), "Failed"),
        ConnectionState::Revoked => return None,
    };
    let lead = match dot {
        Some(dot) => div()
            .flex_none()
            .size(px(6.))
            .rounded_full()
            .bg(dot)
            .into_any_element(),
        None => mini_spinner(SharedString::from(format!("agent-verifying-{id}"))),
    };
    Some(
        row()
            .flex_none()
            .gap(px(6.))
            .child(lead)
            .child(quiet_text(label)),
    )
}

impl RepositoryPanel {
    /// Prepares the inline form after it opens: device sign-in starts at
    /// once; credential forms get the right placeholder and focus.
    fn agent_form_opened(&mut self, agent: AgentId, cx: &mut Context<Self>) {
        match self.agents.edit {
            Some((open, method)) if open == agent && method.interactive() => {
                let allowed = self
                    .agents
                    .selection
                    .as_ref()
                    .is_some_and(|binding| binding.can_submit(self.agents.supports_reconnect));
                if method == ConnectionMethod::GoogleSignIn {
                    self.agents.secret.update(cx, |input, cx| {
                        input.set_placeholder("Paste the code from Google".into(), cx)
                    });
                }
                if allowed && !self.unfinished_agent_login() {
                    self.submit_agent(cx);
                }
            }
            Some((open, method)) if open == agent => {
                let placeholder = if method == ConnectionMethod::SetupToken {
                    "Paste the setup token"
                } else {
                    "Paste an API key"
                };
                self.agents.secret.update(cx, |input, cx| {
                    input.set_placeholder(placeholder.into(), cx);
                    input.focus(cx);
                });
            }
            _ => {}
        }
        cx.notify();
    }
    /// "Connect" and "Add another account": a new connection, signed in the
    /// agent's default way.
    fn connect_agent(&mut self, agent: AgentId, owner: Option<Owner>, cx: &mut Context<Self>) {
        if self.owner != owner {
            return;
        }
        self.cancel_agent_edit(cx);
        // Signing in from the agent rows is always the member's own connection.
        self.agents.set_form_owner(ConnectionOwner::Member);
        self.agents.credential_owner = ConnectionOwner::Member;
        self.select_agent_target(agent, None, owner, cx);
        self.agent_form_opened(agent, cx);
    }
    /// Signs an existing connection in again, keeping its identity so tasks
    /// pinned to it carry on.
    fn reconnect_agent(
        &mut self,
        agent: AgentId,
        connection: String,
        owner: Option<Owner>,
        cx: &mut Context<Self>,
    ) {
        if self.owner != owner {
            return;
        }
        self.cancel_agent_edit(cx);
        self.agents.set_form_owner(ConnectionOwner::Member);
        self.select_agent_target(agent, Some(connection), owner, cx);
        self.agent_form_opened(agent, cx);
    }
    /// Swaps the open form to another way of connecting, as a new connection.
    fn switch_agent_method(
        &mut self,
        agent: AgentId,
        method: ConnectionMethod,
        cx: &mut Context<Self>,
    ) {
        let Some(owner) = self.owner.clone() else {
            return;
        };
        if self.agents.abandoned.is_some() {
            return;
        }
        if self.agents.edit.is_some_and(|(open, _)| open != agent) {
            self.cancel_agent_edit(cx);
        } else {
            self.cancel_agent_login(cx);
        }
        self.agents.recovery_target = None;
        self.agents.recovery_open = false;
        self.agents.selection = Some(Binding {
            owner,
            agent: agent.as_str().into(),
            connection: None,
            idempotency_key: uuid::Uuid::new_v4().to_string(),
            operation: None,
        });
        self.agents.login_binding = None;
        self.agents.operation = None;
        self.agents.managed_connection = None;
        self.agents.error = None;
        self.agents.edit = Some((agent, method));
        self.agents.connected = None;
        self.agents
            .secret
            .update(cx, |input, cx| input.set_value(String::new(), cx));
        self.agent_form_opened(agent, cx);
    }
    /// Stops a sign-in in progress: on the server if it has started, or as
    /// soon as its code arrives if not.
    fn cancel_agent_login(&mut self, cx: &mut Context<Self>) {
        let started = self
            .agents
            .operation
            .as_mut()
            .filter(|o| matches!(o.state, LoginState::Queued | LoginState::Authorizing))
            .map(|operation| {
                operation.state = LoginState::Cancelled;
                operation.operation_id.clone()
            });
        if let Some(id) = started {
            self.call(
                "agent-cancel",
                methods::CLOUD_AGENT_LOGIN_CANCEL,
                json!({"operationId":id}),
                cx,
            );
        } else if self
            .pending
            .values()
            .any(|pending| pending.kind == "agent-login")
        {
            self.agents.abandoned = self
                .agents
                .login_binding
                .as_ref()
                .map(|binding| binding.idempotency_key.clone());
        }
    }
    /// Closes the open form, cancelling any sign-in it started.
    fn cancel_agent_edit(&mut self, cx: &mut Context<Self>) {
        if self.agents.edit.is_none() {
            return;
        }
        self.cancel_agent_login(cx);
        self.agents.close_edit(cx);
        self.agents.error = None;
        cx.notify();
    }
    fn disconnect_agent(
        &mut self,
        connection: String,
        owner: Option<Owner>,
        cx: &mut Context<Self>,
    ) {
        if self.owner != owner {
            return;
        }
        if self.agents.managed_connection.as_deref() == Some(connection.as_str()) {
            self.cancel_agent_edit(cx);
        }
        self.agents.disconnecting.insert(connection.clone());
        self.call(
            "agent-disconnect",
            methods::CLOUD_AGENT_DISCONNECT,
            json!({"connectionId":connection}),
            cx,
        );
        cx.notify();
    }
    fn copy_agent_code(&mut self, code: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(code));
        self.agents.copied = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(1500))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.agents.copied = None;
                cx.notify();
            });
        }));
        cx.notify();
    }
    /// Sends the code Google's page showed to the pending Antigravity
    /// sign-in. False when no sign-in is waiting for a code, so the caller
    /// starts one instead.
    fn send_agent_login_code(&mut self, agent: AgentId, cx: &mut Context<Self>) -> bool {
        let Some(operation) = self.agents.operation.as_mut().filter(|o| {
            o.agent == agent
                && o.awaiting_code
                && matches!(o.state, LoginState::Queued | LoginState::Authorizing)
        }) else {
            return false;
        };
        let code = self.agents.secret.read(cx).value(cx).trim().to_owned();
        if code.is_empty() {
            self.agents.error = Some("Paste the code Google showed.".into());
            cx.notify();
            return true;
        }
        // The code goes once; the field never keeps it.
        operation.awaiting_code = false;
        let id = operation.operation_id.clone();
        self.agents
            .secret
            .update(cx, |input, cx| input.set_value(String::new(), cx));
        self.call(
            "agent-code",
            methods::CLOUD_AGENT_LOGIN_CODE,
            json!({"operationId":id,"code":code}),
            cx,
        );
        cx.notify();
        true
    }
    /// Whether this connection can be signed in again in place.
    fn can_reconnect(&self, connection: &AgentConnection) -> bool {
        if connection.method.interactive() {
            self.agents.supports_reconnect
        } else {
            self.agents.supports_reconfigure
        }
    }

    /// Agent accounts: your connections, the workspace's, then Zuse
    /// credits, and the workspace's model policy.
    pub(super) fn render_agents(&self, _window: &Window, cx: &mut Context<Self>) -> Div {
        let busy = self
            .pending
            .values()
            .any(|p| p.kind.starts_with("agent") && p.kind != "agents");
        let mut body = column();
        for (i, agent) in AGENTS.into_iter().enumerate() {
            body = body.child(self.agent_block(i == 0, agent, busy, cx));
        }
        if self.agents.edit.is_none()
            && let Some(error) = &self.agents.error
        {
            body = body.child(
                div()
                    .px(px(s::ROW_PAD_X))
                    .py(px(10.))
                    .border_t_1()
                    .border_color(palette::rgb(BORDER))
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .text_color(s::destructive_text())
                    .child(error.clone()),
            );
        }
        let agents = kit::section(
            "Coding agents",
            "Your own subscriptions and keys. Only your cloud chats in this workspace use them, so connect them again in each workspace. Agents on this computer are under Providers & accounts.",
            Some(
                cs::icon_button("refresh-cloud-agents", "refresh", "Refresh", busy, false)
                    .tip("Refresh")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.agents.error = None;
                        this.call("agents", methods::CLOUD_AGENT_CONNECTIONS, json!({}), cx);
                    }))
                    .into_any_element(),
            ),
            body,
        );
        let workspace = self.owner.as_ref().is_some_and(|o| o.1.is_some());
        // The member's own subscriptions and keys sign in in a dialog; a
        // workspace key's form opens inside the workspace section.
        let workspace_form = (workspace && self.agents.form_owner == ConnectionOwner::Shared)
            .then(|| self.workspace_key_form(busy, cx))
            .flatten();
        let mut root = column()
            .gap(px(kit::SECTION_GAP))
            .child(agents)
            .children(self.agent_dialog(crate::connect_dialog::Over::Window, busy, cx));
        if workspace {
            root = root.child(self.workspace_connections(workspace_form, busy, cx));
            if let Some(error) = self
                .connections
                .error
                .as_ref()
                .filter(|_| self.connections.selected.is_none())
            {
                root = root.child(form::message(error, true));
            }
            if let Some(policy) = self.policy_section(cx) {
                root = root.child(policy);
            }
        }
        root
    }
    /// The connection form for the agent being connected or reconnected,
    /// inside the section that owns the connection.
    fn workspace_key_form(&self, busy: bool, cx: &mut Context<Self>) -> Option<Div> {
        use super::connections::segmented;
        let (agent, method) = self.agents.edit?;
        let label = agent_name(agent);
        let alternative = sign_in_method(agent);
        let workspace_key = self.agents.form_owner == ConnectionOwner::Shared;
        let replacing = self
            .agents
            .selection
            .as_ref()
            .is_some_and(|b| b.connection.is_some());
        let title = match (workspace_key, replacing) {
            (true, false) => format!(
                "Add a workspace {} key",
                match agent {
                    AgentId::Claude => "Anthropic",
                    AgentId::Codex => "OpenAI",
                    AgentId::Grok => "xAI",
                    AgentId::Antigravity => "Google",
                }
            ),
            (true, true) => "Replace workspace key".into(),
            (false, true) if method == ConnectionMethod::ApiKey => "Replace key".into(),
            (false, true) => format!("Reconnect {label}"),
            (false, false) => format!("Connect {label}"),
        };
        let mut header = row()
            .items_center()
            .gap(px(10.))
            .child(div().flex_1().min_w_0().child(s::title_text(title)));
        // Workspace keys are always API keys; a replacement keeps its method.
        if !workspace_key && !replacing && takes_api_key(agent) {
            header = header.child(segmented(
                "agent-method",
                &[
                    (alternative, "Subscription"),
                    (ConnectionMethod::ApiKey, "API key"),
                ],
                method,
                !busy,
                cx,
                move |this, choice, cx| {
                    if this.unfinished_agent_login() {
                        this.agents.error = Some(
                            "Finish or cancel the pending sign-in before changing its method."
                                .into(),
                        );
                        return;
                    }
                    let Some(owner) = this.owner.clone() else {
                        return;
                    };
                    this.agents.selection = Some(Binding {
                        owner,
                        agent: agent.as_str().into(),
                        connection: None,
                        idempotency_key: uuid::Uuid::new_v4().to_string(),
                        operation: None,
                    });
                    this.agents.login_binding = None;
                    this.agents.operation = None;
                    this.agents.credential_owner = if choice == ConnectionMethod::ApiKey {
                        this.agents.form_owner
                    } else {
                        ConnectionOwner::Member
                    };
                    this.agents.edit = Some((agent, choice));
                    this.agents
                        .secret
                        .update(cx, |input, cx| input.set_value(String::new(), cx));
                },
            ));
        }
        let mut form = column()
            .gap(px(10.))
            .p(px(kit::INSET))
            .border_t_1()
            .border_color(kit::hairline())
            .bg(s::frame_bg().opacity(0.35))
            .child(header);
        if method.interactive() {
            let selected = self
                .agents
                .selection
                .as_ref()
                .and_then(|binding| binding.connection.as_deref());
            form = form.child(kit::help(if selected.is_some() {
                "Sign in again with the same account. Existing chats keep their connection."
            } else {
                "Adds a separate account. Existing chats keep their connection."
            }));
            let mut accounts = row().flex_wrap().gap(px(6.));
            for connection in self.agents.connections.iter().filter(|c| {
                self.agents.supports_reconnect
                    && c.agent == agent
                    && c.method == method
                    && c.state != ConnectionState::Revoked
            }) {
                let id = connection.connection_id.clone();
                let expected_owner = self.owner.clone();
                let name = connection
                    .account_label
                    .clone()
                    .unwrap_or_else(|| connection.connection_id.clone());
                accounts = accounts.child(
                    s::choice(
                        SharedString::from(format!("agent-reconnect-{id}")),
                        format!("Reconnect {name}"),
                        selected == Some(id.as_str()),
                    )
                    .flex()
                    .items_center()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_agent_target(
                            agent,
                            Some(id.clone()),
                            expected_owner.clone(),
                            cx,
                        )
                    })),
                );
            }
            let expected_owner = self.owner.clone();
            accounts = accounts.child(
                s::choice("add-agent-account", "Another account", selected.is_none())
                    .flex()
                    .items_center()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_agent_target(agent, None, expected_owner.clone(), cx)
                    })),
            );
            form = form.child(accounts);
            if selected.is_some() && !self.agents.supports_reconnect {
                form = form.child(kit::help(
                    "The server needs an update before this connection can be reauthorized. Another account creates a separate connection.",
                ));
            }
        }
        if method == ConnectionMethod::SetupToken {
            form = form.child(kit::help(
                "Run claude setup-token in your terminal, then paste the token.",
            ));
        }
        if !method.interactive() {
            if replacing {
                form = form.child(kit::help(if self.agents.supports_reconfigure {
                    "The current credential keeps working until the new one is verified."
                } else {
                    "Update this server to replace the credential safely."
                }));
            } else if workspace_key {
                form = form.child(kit::help(
                    "Belongs to the workspace. Members' chats use it after their own connections.",
                ));
            }
            form = form.child(form::line_field(self.agents.secret.clone()));
        }
        if let Some(operation) = self.agents.operation.as_ref().filter(|o| o.agent == agent) {
            if matches!(
                operation.state,
                LoginState::Queued | LoginState::Authorizing
            ) {
                let seconds = ((operation.expires_at - chrono::Utc::now().timestamp_millis())
                    .max(0)
                    / 1000) as u64;
                let mut status = row()
                    .items_center()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(kit::pill(
                        format!("Expires in {}:{:02}", seconds / 60, seconds % 60),
                        Tone::Progress,
                    ))
                    .child(s::description_text(
                        if operation.verification_url.is_some() {
                            "Finish sign-in in your browser."
                        } else if method.interactive() {
                            "Preparing sign-in…"
                        } else {
                            "Verifying the credential…"
                        },
                    ));
                if let Some(code) = &operation.verification_code {
                    let code = code.clone();
                    status = status.child(
                        cs::icon_label_button(
                            "copy-agent-device-code",
                            "copy",
                            SharedString::from(code.clone()),
                            false,
                            false,
                            false,
                        )
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(code.clone()))
                        }),
                    );
                }
                if let Some(url) = operation
                    .verification_url
                    .as_ref()
                    .filter(|u| u.starts_with("https://"))
                {
                    let url = url.clone();
                    status = status.child(
                        cs::icon_label_button(
                            "open-agent-verification",
                            "arrow-up-right",
                            "Open sign-in page",
                            false,
                            false,
                            false,
                        )
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                    );
                }
                let id = operation.operation_id.clone();
                status = status.child(
                    kit::quiet_button("cancel-agent-device-login", "Cancel sign-in").on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.call(
                                "agent-cancel",
                                methods::CLOUD_AGENT_LOGIN_CANCEL,
                                json!({"operationId":id}),
                                cx,
                            )
                        }),
                    ),
                );
                form = form.child(status);
            } else if operation.state == LoginState::Expired {
                form = form.child(form::message(
                    "This code expired. Start sign-in again for a new code.",
                    true,
                ));
            } else if operation.state == LoginState::Error {
                form = form.child(form::message(match operation.error_code.as_deref() {
                    Some("auth_account_mismatch")=>"This sign-in used a different account. Reconnect with the original account, or choose Another account to add it separately. Existing chats were not switched.",
                    Some("auth_identity_review_required")=>"This connection has no verified account identity and needs review before it can be reused. Another account creates a separate connection.",
                    _=>"Sign-in failed. Try again, or add another account.",
                }, true));
            } else if operation.state == LoginState::Connected {
                form = form.child(kit::pill("Connected", Tone::Ready));
            }
        }
        let pending = self.agents.operation.as_ref().is_some_and(|o| {
            o.agent == agent && matches!(o.state, LoginState::Queued | LoginState::Authorizing)
        });
        let can_submit = !pending
            && !(method.interactive()
                && self
                    .agents
                    .selection
                    .as_ref()
                    .is_some_and(|binding| binding.connection.is_some())
                && !self.agents.supports_reconnect)
            && !(!method.interactive() && replacing && !self.agents.supports_reconfigure)
            && !self.unfinished_agent_login();
        let mut actions = row().justify_end().items_center().gap(px(6.));
        if self.agents.login_binding.is_some() {
            actions = actions.child(
                kit::quiet_button("refresh-agent-verification", "Refresh status").on_click(
                    cx.listener(|this, _, _, cx| {
                        this.call("agents", methods::CLOUD_AGENT_CONNECTIONS, json!({}), cx)
                    }),
                ),
            );
        }
        actions = actions.child(
            kit::quiet_button("close-agent-connection", "Cancel").on_click(cx.listener(
                |this, _, _, cx| {
                    this.agents.edit = None;
                    this.agents.recovery_open = false;
                    this.agents.recovery_target = None;
                    this.agents.error = None;
                    this.agents
                        .secret
                        .update(cx, |input, cx| input.set_value(String::new(), cx));
                    cx.notify();
                },
            )),
        );
        if can_submit {
            let label = if method.interactive() {
                "Start sign-in"
            } else if replacing {
                "Verify and replace"
            } else {
                "Verify and add"
            };
            actions = actions.child(
                kit::primary_button("submit-agent-connection", label, !busy).when(!busy, |b| {
                    b.on_click(cx.listener(|this, _, _, cx| this.submit_agent(cx)))
                }),
            );
        }
        Some(form.child(actions))
    }

    /// One agent: its row, any extra accounts under it, and the inline
    /// connect form when it is open.
    fn agent_block(&self, first: bool, agent: AgentId, busy: bool, cx: &mut Context<Self>) -> Div {
        let owner = self.owner.clone();
        let workspace = owner.as_ref().is_some_and(|o| o.1.is_some());
        let accounts: Vec<&AgentConnection> = self
            .agents
            .connections
            .iter()
            .filter(|c| {
                c.agent == agent
                    && c.state != ConnectionState::Revoked
                    && !self.agents.disconnecting.contains(&c.connection_id)
                    // Shared keys are listed under "Shared with workspace".
                    && c.owner != Some(ConnectionOwner::Shared)
            })
            .collect();
        // A workspace key's form opens in the workspace section instead.
        let open = self.agents.edit.is_some_and(|(open, _)| open == agent)
            && self.agents.form_owner != ConnectionOwner::Shared;
        let other_open = self.agents.edit.is_some() && !open;
        let (description, trailing) = match accounts.as_slice() {
            // Signing in happens in the dialog; the row says so meanwhile.
            [] if open => (
                String::new(),
                Some(
                    row()
                        .gap(px(6.))
                        .child(mini_spinner(SharedString::from(format!(
                            "agent-connecting-{}",
                            agent.as_str()
                        ))))
                        .child(quiet_text("Connecting…"))
                        .into_any_element(),
                ),
            ),
            [] => (
                String::new(),
                Some({
                    // One primary action at a time: another agent's open
                    // form owns it.
                    let id = SharedString::from(format!("cloud-agent-{}", agent.as_str()));
                    let button = if other_open {
                        cs::button(id, "Connect", false, busy, false)
                    } else {
                        kit::primary_button(id, "Connect", !busy)
                    };
                    let owner = owner.clone();
                    button
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.connect_agent(agent, owner.clone(), cx)
                        }))
                        .into_any_element()
                }),
            ),
            [account] => (
                owned_account_name(account, workspace),
                Some(self.account_trailing(agent, account, true, busy, cx)),
            ),
            // Each account row below carries its own status.
            many => (
                format!("{} accounts", many.len()),
                Some(self.agent_menu(agent, None, busy, cx)),
            ),
        };
        let mut block = column()
            .when(!first, |v| {
                v.border_t_1().border_color(palette::rgb(BORDER))
            })
            .child(kit::row_item(
                true,
                Some(agent_tile(agent).into_any_element()),
                agent_name(agent),
                description,
                trailing,
            ));
        if accounts.len() > 1 {
            for account in &accounts {
                block = block.child(
                    s::row(true)
                        .flex_nowrap()
                        .pl(px(NESTED))
                        .py(px(6.))
                        .min_h(px(40.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .text_color(palette::rgb(TEXT))
                                .child(owned_account_name(account, workspace)),
                        )
                        .child(self.account_trailing(agent, account, false, busy, cx)),
                );
            }
        }
        block
    }

    /// Status, a "Reconnect" key when the account needs one, and its menu.
    fn account_trailing(
        &self,
        agent: AgentId,
        account: &AgentConnection,
        only: bool,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let owner = self.owner.clone();
        let id = account.connection_id.clone();
        let needs_sign_in = matches!(
            account.state,
            ConnectionState::ReconnectRequired | ConnectionState::Error
        ) && self.can_reconnect(account)
            && self.agents.edit.is_none();
        let menu = self.agent_menu(agent, Some((account, only)), busy, cx);
        row()
            .gap(px(10.))
            .when_some(connection_status(&id, account.state), |v, s| v.child(s))
            .when(needs_sign_in, |v| {
                let id = id.clone();
                v.child(
                    cs::button(
                        SharedString::from(format!("agent-reconnect-{id}")),
                        "Reconnect",
                        false,
                        busy,
                        false,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.reconnect_agent(agent, id.clone(), owner.clone(), cx)
                    })),
                )
            })
            .child(menu)
            .into_any_element()
    }

    /// The "…" menu: per account (sign in again, disconnect) and, on the
    /// agent's own row, adding accounts.
    fn agent_menu(
        &self,
        agent: AgentId,
        account: Option<(&AgentConnection, bool)>,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut items = vec![];
        // The agent's own row adds accounts; nested account rows don't.
        if account.is_none_or(|(_, only)| only) {
            let owner = self.owner.clone();
            items.push(MenuItem {
                id: format!("agent-add-{}", agent.as_str()).into(),
                glyph: "plus",
                label: "Add another account".into(),
                danger: false,
                run: std::rc::Rc::new(move |this, _, cx| {
                    this.connect_agent(agent, owner.clone(), cx)
                }),
            });
            if takes_api_key(agent) {
                items.push(MenuItem {
                    id: format!("agent-api-key-{}", agent.as_str()).into(),
                    glyph: "key-minimalistic",
                    label: "Use API key".into(),
                    danger: false,
                    run: std::rc::Rc::new(move |this, _, cx| {
                        this.switch_agent_method(agent, ConnectionMethod::ApiKey, cx)
                    }),
                });
            }
        }
        if let Some((account, _)) = account.filter(|(a, _)| self.can_reconnect(a)) {
            let id = account.connection_id.clone();
            let owner = self.owner.clone();
            items.push(MenuItem {
                id: format!("agent-reconnect-item-{id}").into(),
                glyph: "refresh",
                label: if account.method.interactive() {
                    "Sign in again"
                } else {
                    "Replace credential"
                }
                .into(),
                danger: false,
                run: std::rc::Rc::new(move |this, _, cx| {
                    this.reconnect_agent(agent, id.clone(), owner.clone(), cx)
                }),
            });
        }
        if let Some((account, _)) = account {
            let id = account.connection_id.clone();
            let owner = self.owner.clone();
            items.push(MenuItem {
                id: format!("agent-disconnect-{id}").into(),
                glyph: "trash-bin-minimalistic",
                label: "Disconnect".into(),
                danger: true,
                run: std::rc::Rc::new(move |this, _, cx| {
                    this.disconnect_agent(id.clone(), owner.clone(), cx)
                }),
            });
        }
        let id = match account {
            Some((account, _)) => format!("agent-account-menu-{}", account.connection_id),
            None => format!("agent-menu-{}", agent.as_str()),
        };
        self.overflow_menu(
            id.into(),
            format!("{} account options", agent_name(agent)).into(),
            busy,
            items,
            cx,
        )
    }
}

/// The plan or account an agent's subscription runs on, for onboarding.
fn plan_line(agent: AgentId) -> &'static str {
    match agent {
        AgentId::Claude => "Runs on your Claude plan",
        AgentId::Codex => "Runs on your ChatGPT plan",
        AgentId::Grok => "Runs on your SuperGrok plan",
        AgentId::Antigravity => "Runs on your Google account",
    }
}

/// Who the agent signs in with.
fn provider(agent: AgentId) -> &'static str {
    match agent {
        AgentId::Claude => "Claude",
        AgentId::Codex => "ChatGPT",
        AgentId::Grok => "xAI",
        AgentId::Antigravity => "Google",
    }
}

fn product_name(agent: AgentId) -> &'static str {
    match agent {
        AgentId::Claude => "Claude Code",
        other => agent_name(other),
    }
}

impl RepositoryPanel {
    /// Starts signing `agent` in as its Connect button does. For fixtures.
    #[doc(hidden)]
    pub fn fixture_connect_agent(&mut self, agent: AgentId, cx: &mut Context<Self>) {
        let owner = self.owner.clone();
        self.connect_agent(agent, owner, cx);
    }
    /// Opens `agent`'s form on another way of connecting. For fixtures.
    #[doc(hidden)]
    pub fn fixture_switch_agent_method(
        &mut self,
        agent: AgentId,
        method: ConnectionMethod,
        cx: &mut Context<Self>,
    ) {
        self.switch_agent_method(agent, method, cx);
    }
    /// Whether a sign-in dialog (or its connected state) is showing.
    /// Onboarding draws it in place of the step while it is.
    pub fn agent_dialog_open(&self) -> bool {
        self.agents.connected.is_some()
            || (self.agents.edit.is_some() && self.agents.form_owner != ConnectionOwner::Shared)
    }
    /// Onboarding's AI subscriptions: one card with a row per agent and a
    /// small Connect button. A sign-in takes the step's place.
    pub(super) fn onboarding_agents(&self, cx: &mut Context<Self>) -> Div {
        let busy = self
            .pending
            .values()
            .any(|p| p.kind.starts_with("agent") && p.kind != "agents");
        if self.agent_dialog_open() {
            return column().w_full().children(self.agent_dialog(
                crate::connect_dialog::Over::InPlace,
                busy,
                cx,
            ));
        }
        let owner = self.owner.clone();
        let mut rows = Vec::new();
        for (index, agent) in AGENTS.into_iter().enumerate() {
            let connected = self.agents.connections.iter().any(|c| {
                c.agent == agent
                    && c.state == ConnectionState::Connected
                    && c.owner != Some(ConnectionOwner::Shared)
                    && !self.agents.disconnecting.contains(&c.connection_id)
            });
            let open = self.agents.edit.is_some_and(|(open, _)| open == agent);
            let trailing = if connected {
                look::connected("Connected").into_any_element()
            } else if open {
                look::spinner(
                    SharedString::from(format!("onboarding-agent-wait-{}", agent.as_str())),
                    14.,
                )
            } else {
                let owner = owner.clone();
                look::small_button(
                    SharedString::from(format!("onboarding-agent-{}", agent.as_str())),
                    "Connect",
                )
                .when(!busy, |b| {
                    b.on_click(cx.listener(move |this, _, _, cx| {
                        this.connect_agent(agent, owner.clone(), cx)
                    }))
                })
                .into_any_element()
            };
            rows.push(
                look::list_row(
                    index == 0,
                    Some(
                        look::tile(agent_tile(agent).bg(gpui::transparent_black()))
                            .into_any_element(),
                    ),
                    product_name(agent),
                    plan_line(agent),
                    Some(trailing),
                )
                .into_any_element(),
            );
        }
        column()
            .w_full()
            .gap(px(12.))
            .child(look::card(rows))
            .when(self.agents.edit.is_none(), |v| {
                v.when_some(self.agents.error.clone(), |v, e| v.child(look::error(e)))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{AGENTS, sign_in_method, takes_api_key};
    use zuse_protocol::{cloud_computers::AgentId, cloud_connections::ConnectionMethod};

    #[test]
    fn antigravity_signs_in_with_google_and_takes_no_key() {
        assert!(AGENTS.contains(&AgentId::Antigravity));
        assert_eq!(
            sign_in_method(AgentId::Antigravity),
            ConnectionMethod::GoogleSignIn
        );
        assert!(sign_in_method(AgentId::Antigravity).interactive());
        assert!(!takes_api_key(AgentId::Antigravity));
        assert_eq!(
            sign_in_method(AgentId::Claude),
            ConnectionMethod::SetupToken
        );
        assert_eq!(sign_in_method(AgentId::Grok), ConnectionMethod::DeviceCode);
        assert!(takes_api_key(AgentId::Grok));
    }
}

/// Each connection and its state, to tell when the set of agents changed.
fn connection_states(connections: &[AgentConnection]) -> Vec<(&str, ConnectionState)> {
    let mut states: Vec<_> = connections
        .iter()
        .map(|c| (c.connection_id.as_str(), c.state))
        .collect();
    states.sort_by(|a, b| a.0.cmp(b.0));
    states
}
