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

/// A pasted token or key: saving it answers at once, whether it works comes
/// later, when the server has tried it.
#[derive(PartialEq, Debug)]
enum Check {
    None,
    /// The new connection the server is trying.
    Waiting(String),
    /// It didn't work, with the server's reason.
    Refused(Option<String>),
}

pub(super) struct AgentView {
    connections: Vec<AgentConnection>,
    /// Recent sign-ins that ended without ever connecting. They are not
    /// accounts: each only says "Sign-in didn't finish" next to its
    /// agent's Connect until dismissed or a sign-in succeeds.
    failed_sign_ins: Vec<AgentConnection>,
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
    /// How the token or key pasted in the open form is doing.
    check: Check,
    /// Agents whose account list was opened or closed by hand. Others show
    /// their accounts only while one needs attention.
    expanded: Vec<(AgentId, bool)>,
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
            failed_sign_ins: vec![],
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
            check: Check::None,
            expanded: vec![],
            _submit: submit,
        }
    }
    pub fn reset(&mut self, cx: &mut Context<RepositoryPanel>) {
        self.connections.clear();
        self.failed_sign_ins.clear();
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
        self.check = Check::None;
        self.expanded.clear();
        self.secret
            .update(cx, |input, cx| input.set_value(String::new(), cx));
    }
    /// Whether `agent`'s account list is open: as last toggled, else only
    /// while one of its accounts needs attention.
    fn is_expanded(&self, agent: AgentId, attention: bool) -> bool {
        self.expanded
            .iter()
            .find(|(a, _)| *a == agent)
            .map_or(attention, |(_, open)| *open)
    }
    fn toggle_expanded(&mut self, agent: AgentId, attention: bool) {
        let open = !self.is_expanded(agent, attention);
        self.expanded.retain(|(a, _)| *a != agent);
        self.expanded.push((agent, open));
    }
}
impl AgentView {
    /// Closes the inline connect form without touching any sign-in state.
    fn close_edit(&mut self, cx: &mut Context<RepositoryPanel>) {
        self.edit = None;
        self.check = Check::None;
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
        // The server drops this agent's earlier failed sign-ins too.
        self.failed_sign_ins.retain(|c| c.agent != operation.agent);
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
                    Ok(mut connections) => {
                        let failed: Vec<AgentConnection> =
                            serde_json::from_value(data["failedSignIns"].clone())
                                .unwrap_or_default();
                        if let Check::Waiting(id) = &self.agents.check
                            && let Some(tried) = connections
                                .iter()
                                .chain(&failed)
                                .find(|c| &c.connection_id == id)
                                .cloned()
                        {
                            self.agent_checked(&tried, cx);
                        }
                        // A sign-in that never connected is not an account.
                        // Servers before `failedSignIns` still list them.
                        connections.retain(|c| !c.failed_sign_in());
                        // A hidden row stays hidden until the server agrees
                        // it is gone; a stale reply can't bring it back.
                        self.agents.disconnecting.retain(|id| {
                            connections.iter().chain(&failed).any(|c| {
                                &c.connection_id == id && c.state != ConnectionState::Revoked
                            })
                        });
                        self.agents.failed_sign_ins = failed;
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
                    self.agents.connections.push(connection.clone());
                    if let Some(operation) = proposal {
                        self.receive_agents(
                            "agent-login",
                            serde_json::to_value(operation).unwrap_or(Value::Null),
                            cx,
                        );
                    } else {
                        self.agents.login_binding = None;
                        if self.agents.form_owner == ConnectionOwner::Shared {
                            self.agents.edit = None;
                        } else if self.agents.edit.is_some() {
                            self.agent_checked(&connection, cx);
                        }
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
    /// What the server says about the token or key the open form waits for:
    /// the form stays until it is known to work.
    fn agent_checked(&mut self, tried: &AgentConnection, cx: &mut Context<Self>) {
        match tried.state {
            ConnectionState::Pending => {
                self.agents.check = Check::Waiting(tried.connection_id.clone());
            }
            ConnectionState::Connected => {
                self.agents.connected = Some(tried.agent);
                self.agents.close_edit(cx);
            }
            _ => {
                self.agents.check = Check::Refused(tried.error_code.clone());
                // The next one is a new request, not this one repeated.
                if let Some(binding) = self.agents.selection.as_mut() {
                    binding.idempotency_key = uuid::Uuid::new_v4().to_string();
                }
            }
        }
    }
    fn schedule_agent_poll(&mut self, cx: &mut Context<Self>) {
        // Someone is watching a check, so it doesn't rely on a hint that a
        // list already on its way would swallow.
        let watched = matches!(self.agents.check, Check::Waiting(_));
        if self.account_feed_live && !watched {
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
        self.agents.check = Check::None;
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
        if matches!(self.agents.check, Check::Waiting(_)) {
            return;
        }
        self.agents.check = Check::None;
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
pub(super) fn agent_mark(agent: AgentId) -> AnyElement {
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

/// What an account is called in its agent's row: its label (an email or
/// plan), else how it signed in. In an organization workspace it also says
/// whose it is: "You" for the member's own, "Shared with workspace"
/// otherwise.
fn owned_account_name(connection: &AgentConnection, workspace: bool) -> String {
    with_owner(account_name(connection), connection, workspace)
}

fn with_owner(name: String, connection: &AgentConnection, workspace: bool) -> String {
    if !workspace {
        return name;
    }
    let owner = connection.owner.unwrap_or(ConnectionOwner::Member);
    format!("{name} · {}", owner.label())
}

/// What a sign-in that never connected says next to its agent.
fn failed_sign_in_text(attempt: &AgentConnection) -> String {
    if attempt.method.interactive() {
        "Sign-in didn't finish — try again".into()
    } else {
        "The key wasn't accepted — try again".into()
    }
}

/// The account's own label, if it has one.
fn account_label(connection: &AgentConnection) -> Option<String> {
    connection
        .account_label
        .as_deref()
        .map(str::trim)
        .filter(|label| !label.is_empty())
        .map(str::to_owned)
}

/// An agent's only account: its label, else how it signed in.
fn account_name(connection: &AgentConnection) -> String {
    account_label(connection).unwrap_or_else(|| match connection.method {
        ConnectionMethod::ApiKey => "API key".into(),
        ConnectionMethod::SetupToken => "Setup token".into(),
        ConnectionMethod::DeviceCode | ConnectionMethod::GoogleSignIn => {
            format!("Signed in with {}", provider(connection.agent))
        }
    })
}

/// One of several accounts: its label, else "API key" or "Account 2", so
/// lines without a label still tell apart.
fn listed_account_name(connection: &AgentConnection, position: usize) -> String {
    account_label(connection).unwrap_or_else(|| match connection.method {
        ConnectionMethod::ApiKey => "API key".into(),
        _ => format!("Account {}", position + 1),
    })
}

/// Whether the account has to be signed in again before chats can use it.
fn needs_attention(connection: &AgentConnection) -> bool {
    matches!(
        connection.state,
        ConnectionState::ReconnectRequired | ConnectionState::Error
    )
}

/// The muted line under an agent's name: "Not connected", the account
/// (and why it has to sign in again), "2 accounts" or
/// "2 accounts · 1 needs attention".
fn agent_subtitle(accounts: &[&AgentConnection], workspace: bool) -> String {
    match accounts {
        [] => "Not connected".into(),
        [account] => {
            let name = owned_account_name(account, workspace);
            match account.state {
                ConnectionState::ReconnectRequired => format!("{name} · Signed out"),
                ConnectionState::Error => format!("{name} · Sign-in failed"),
                _ => name,
            }
        }
        many => {
            let attention = many.iter().filter(|c| needs_attention(c)).count();
            if attention == 0 {
                format!("{} accounts", many.len())
            } else {
                format!("{} accounts · {attention} needs attention", many.len())
            }
        }
    }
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

/// A connection's status: a dot and one muted word. Revoked shows nothing.
fn connection_status(id: &str, state: ConnectionState) -> Option<Div> {
    let tone = match state {
        ConnectionState::Connected => Tone::Ready,
        ConnectionState::Pending => {
            return Some(
                row()
                    .flex_none()
                    .gap(px(6.))
                    .child(mini_spinner(SharedString::from(format!(
                        "agent-verifying-{id}"
                    ))))
                    .child(quiet_text("Verifying")),
            );
        }
        ConnectionState::ReconnectRequired => {
            return Some(kit::status("Signed out", Tone::Attention));
        }
        ConnectionState::Error => Tone::Error,
        ConnectionState::Revoked => return None,
    };
    Some(kit::status(
        if tone == Tone::Ready {
            "Connected"
        } else {
            "Failed"
        },
        tone,
    ))
}

/// A row's one text action ("Connect", "Reconnect"): borderless on a
/// subtle fill, never the accent, which stays with the sign-in dialog.
/// `attention` tints it for an account that has to sign in again.
fn row_button(
    id: impl Into<ElementId>,
    label: &'static str,
    busy: bool,
    attention: bool,
) -> Stateful<Div> {
    let button = cs::button(id, label, false, busy, false);
    if attention {
        let danger = s::destructive_text();
        button.bg(danger.opacity(0.12)).text_color(danger)
    } else {
        button.bg(s::frame_bg().opacity(0.7))
    }
}

/// Holds the "⋯" column open on rows without a menu, so actions line up.
fn menu_spacer() -> Div {
    div().flex_none().w(px(28.)).h(px(28.))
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
        self.agents.check = Check::None;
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
                    .child(SensitiveText::new(error.clone())),
            );
        }
        let agents = kit::section(
            "Coding agents",
            "Your own subscriptions and keys. Only your cloud chats in this workspace use them, so connect them again in each workspace. Agents on this computer are under Local agents.",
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

    /// One agent: a single row (its mark, name, one summary line, one status
    /// and one action) and, when several accounts are open, a line per
    /// account under it.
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
        // A recent sign-in that never connected is not an account: it only
        // says so next to Connect until dismissed or a sign-in succeeds.
        let failed = self
            .agents
            .failed_sign_ins
            .iter()
            .find(|c| {
                c.agent == agent
                    && c.owner != Some(ConnectionOwner::Shared)
                    && !self.agents.disconnecting.contains(&c.connection_id)
            })
            .filter(|_| !open);
        let attention = accounts.iter().any(|c| needs_attention(c));
        let many = accounts.len() > 1;
        let expanded = many && self.agents.is_expanded(agent, attention);
        let key = agent.as_str();
        let mut status: Option<AnyElement> = None;
        let mut action: Option<AnyElement> = None;
        let mut menu: Option<AnyElement> = None;
        match accounts.as_slice() {
            // Signing in happens in the dialog; the row says so meanwhile.
            [] if open => {
                status = Some(
                    row()
                        .gap(px(6.))
                        .child(mini_spinner(SharedString::from(format!(
                            "agent-connecting-{key}"
                        ))))
                        .child(quiet_text("Connecting…"))
                        .into_any_element(),
                );
            }
            [] => {
                let owner = owner.clone();
                status = failed.map(|attempt| self.dismiss_failed_sign_in(attempt, busy, cx));
                action = Some(
                    row_button(
                        SharedString::from(format!("cloud-agent-{key}")),
                        "Connect",
                        busy,
                        false,
                    )
                    .when(!busy, |b| {
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            this.connect_agent(agent, owner.clone(), cx)
                        }))
                    })
                    .into_any_element(),
                );
            }
            [account] => {
                if self.reconnect_offered(account) {
                    action = Some(self.reconnect_button(agent, account, busy, cx));
                } else {
                    status = connection_status(&account.connection_id, account.state)
                        .map(IntoElement::into_any_element);
                }
                menu = Some(self.agent_menu(agent, Some((account, true)), busy, cx));
            }
            many => {
                status = Some(if attention {
                    kit::status("Needs attention", Tone::Attention).into_any_element()
                } else if many.iter().all(|c| c.state == ConnectionState::Connected) {
                    kit::status("Connected", Tone::Ready).into_any_element()
                } else {
                    row()
                        .gap(px(6.))
                        .child(mini_spinner(SharedString::from(format!(
                            "agent-verifying-{key}"
                        ))))
                        .child(quiet_text("Verifying"))
                        .into_any_element()
                });
                menu = Some(self.agent_menu(agent, None, busy, cx));
            }
        }
        let subtitle = s::description_text(match failed {
            Some(attempt) if accounts.is_empty() => failed_sign_in_text(attempt),
            _ => agent_subtitle(&accounts, workspace),
        })
        .truncate();
        let subtitle = if many {
            // Several accounts fold under the row; the chevron says so.
            row().min_w_0().gap(px(4.)).child(subtitle).child(
                icon(if expanded {
                    "alt-arrow-up"
                } else {
                    "alt-arrow-down"
                })
                .flex_none()
                .size(px(12.))
                .text_color(palette::rgb(MUTED)),
            )
        } else {
            subtitle
        };
        let summary = div()
            .id(SharedString::from(format!("cloud-agent-row-{key}")))
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(s::ROW_GAP))
            .child(agent_tile(agent))
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(s::title_text(agent_name(agent)).truncate())
                    .child(subtitle),
            )
            // With several accounts the row opens and closes their list.
            .when(many, |v| {
                v.role(Role::Button)
                    .tab_index(0)
                    .aria_label(SharedString::from(format!(
                        "{} accounts",
                        agent_name(agent)
                    )))
                    .aria_expanded(expanded)
                    .cursor_pointer()
                    .rounded(px(6.))
                    .focus_visible(|v| v.bg(s::frame_bg().opacity(0.6)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.agents.toggle_expanded(agent, attention);
                        cx.notify();
                    }))
            });
        let line = s::row(true).flex_nowrap().child(summary).child(
            row()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .children(status)
                .children(action)
                .child(menu.unwrap_or_else(|| menu_spacer().into_any_element())),
        );
        let mut block = column()
            .when(!first, |v| {
                v.border_t_1().border_color(palette::rgb(BORDER))
            })
            .child(line);
        // With accounts already listed, a failed extra sign-in gets its own
        // line under the row.
        if let Some(attempt) = failed.filter(|_| !accounts.is_empty()) {
            let owner = owner.clone();
            block = block.child(
                row()
                    .ml(px(NESTED))
                    .mr(px(s::ROW_PAD_X))
                    .mb(px(8.))
                    .h(px(32.))
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(palette::rgb(MUTED))
                            .child(failed_sign_in_text(attempt)),
                    )
                    .child(self.dismiss_failed_sign_in(attempt, busy, cx))
                    .child(
                        row_button(
                            SharedString::from(format!("agent-failed-retry-{key}")),
                            "Try again",
                            busy,
                            false,
                        )
                        .when(!busy, |b| {
                            b.on_click(cx.listener(move |this, _, _, cx| {
                                this.connect_agent(agent, owner.clone(), cx)
                            }))
                        }),
                    ),
            );
        }
        if expanded {
            let mut list = column()
                .ml(px(NESTED))
                .mr(px(s::ROW_PAD_X))
                .mb(px(8.))
                .border_t_1()
                .border_color(palette::rgb(BORDER).opacity(0.5));
            for (position, account) in accounts.iter().enumerate() {
                list = list.child(self.account_line(agent, account, position, workspace, busy, cx));
            }
            block = block.child(list);
        }
        block
    }

    /// Forgets a sign-in that never connected: the server drops it.
    fn dismiss_failed_sign_in(
        &self,
        attempt: &AgentConnection,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = attempt.connection_id.clone();
        let owner = self.owner.clone();
        kit::icon_button(
            SharedString::from(format!("agent-failed-dismiss-{id}")),
            "close",
            "Dismiss",
            busy,
        )
        .on_click(
            cx.listener(move |this, _, _, cx| this.disconnect_agent(id.clone(), owner.clone(), cx)),
        )
        .into_any_element()
    }

    /// One of several accounts, on one line: an initial, its name, its
    /// status (or "Reconnect" when it has to sign in again) and its menu.
    fn account_line(
        &self,
        agent: AgentId,
        account: &AgentConnection,
        position: usize,
        workspace: bool,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let name = with_owner(listed_account_name(account, position), account, workspace);
        let initial = account_label(account).unwrap_or_else(|| (position + 1).to_string());
        let trailing = if self.reconnect_offered(account) {
            Some(self.reconnect_button(agent, account, busy, cx))
        } else {
            connection_status(&account.connection_id, account.state)
                .map(IntoElement::into_any_element)
        };
        row()
            .h(px(40.))
            .gap(px(10.))
            .child(super::presentation::avatar(&initial, None, 20.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(palette::rgb(TEXT))
                    .child(SensitiveText::new(name)),
            )
            .child(
                row()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .children(trailing)
                    .child(self.agent_menu(agent, Some((account, false)), busy, cx)),
            )
    }

    /// Whether the account's row offers "Reconnect" as its action.
    fn reconnect_offered(&self, account: &AgentConnection) -> bool {
        needs_attention(account) && self.can_reconnect(account) && self.agents.edit.is_none()
    }

    fn reconnect_button(
        &self,
        agent: AgentId,
        account: &AgentConnection,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let owner = self.owner.clone();
        let id = account.connection_id.clone();
        row_button(
            SharedString::from(format!("agent-reconnect-{id}")),
            "Reconnect",
            busy,
            true,
        )
        .when(!busy, |b| {
            b.on_click(cx.listener(move |this, _, _, cx| {
                this.reconnect_agent(agent, id.clone(), owner.clone(), cx)
            }))
        })
        .into_any_element()
    }

    /// The "⋯" menu. On the agent's row: adding an account or a key, and,
    /// with one account, that account's actions. On an account's line: only
    /// that account's (sign in again, remove).
    fn agent_menu(
        &self,
        agent: AgentId,
        account: Option<(&AgentConnection, bool)>,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut items = vec![];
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
                    "Reconnect"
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
                label: "Remove".into(),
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
    use super::{AGENTS, agent_subtitle, listed_account_name, sign_in_method, takes_api_key};
    use zuse_protocol::{
        cloud_computers::AgentId,
        cloud_connections::{AgentConnection, ConnectionMethod, ConnectionOwner, ConnectionState},
    };

    fn account(
        method: ConnectionMethod,
        state: ConnectionState,
        label: Option<&str>,
    ) -> AgentConnection {
        AgentConnection {
            owner: None,
            connection_id: "c".into(),
            agent: AgentId::Codex,
            method,
            state,
            account_label: label.map(str::to_owned),
            expires_at: None,
            version: 1,
            error_code: None,
            credential_update: None,
            credential_update_key: None,
        }
    }

    #[test]
    fn an_agents_row_summarizes_its_accounts_in_one_line() {
        use ConnectionMethod::*;
        use ConnectionState::*;
        assert_eq!(agent_subtitle(&[], false), "Not connected");
        let plan = account(SetupToken, Connected, Some("Claude Max"));
        assert_eq!(agent_subtitle(&[&plan], false), "Claude Max");
        let mut mine = plan.clone();
        mine.owner = Some(ConnectionOwner::Member);
        assert_eq!(
            agent_subtitle(&[&mine], true),
            format!("Claude Max · {}", ConnectionOwner::Member.label())
        );
        let unlabelled = account(DeviceCode, Connected, None);
        assert_eq!(
            agent_subtitle(&[&unlabelled], false),
            "Signed in with ChatGPT"
        );
        let failed = account(DeviceCode, Error, None);
        assert_eq!(
            agent_subtitle(&[&failed], false),
            "Signed in with ChatGPT · Sign-in failed"
        );
        let mut signed_out = plan.clone();
        signed_out.state = ReconnectRequired;
        assert_eq!(
            agent_subtitle(&[&signed_out], false),
            "Claude Max · Signed out"
        );
        assert_eq!(
            agent_subtitle(&[&failed, &plan], false),
            "2 accounts · 1 needs attention"
        );
        assert_eq!(agent_subtitle(&[&unlabelled, &plan], false), "2 accounts");
    }

    #[test]
    fn listed_accounts_never_read_as_a_bare_signed_in() {
        use ConnectionMethod::*;
        use ConnectionState::*;
        let email = account(DeviceCode, Connected, Some(" you@example.com "));
        assert_eq!(listed_account_name(&email, 0), "you@example.com");
        let blank = account(DeviceCode, Error, Some("  "));
        assert_eq!(listed_account_name(&blank, 1), "Account 2");
        let key = account(ApiKey, Connected, None);
        assert_eq!(listed_account_name(&key, 0), "API key");
    }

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

/// The accounts Settings → Agent accounts lists under one agent.
#[derive(Clone, Debug)]
pub struct ListedAgent {
    pub agent: &'static str,
    /// Account names as the rows show them; empty shows "Connect".
    pub accounts: Vec<String>,
}

/// See [`RepositoryPanel::listed_agent_accounts`].
#[derive(Clone, Debug)]
pub struct ListedAgentAccounts {
    /// The agents list arrived and nothing is in flight.
    pub loaded: bool,
    pub agents: Vec<ListedAgent>,
    pub error: Option<String>,
}

impl RepositoryPanel {
    /// What Settings → Agent accounts shows for the member's own accounts,
    /// with the same rules as [`Self::agent_block`]: the desktop release
    /// gate compares it with what is connected.
    pub fn listed_agent_accounts(&self) -> ListedAgentAccounts {
        let workspace = self.owner.as_ref().is_some_and(|o| o.1.is_some());
        ListedAgentAccounts {
            loaded: self.loaded
                && !self
                    .pending
                    .values()
                    .any(|pending| pending.kind == "agents"),
            agents: AGENTS
                .iter()
                .map(|agent| ListedAgent {
                    agent: agent.as_str(),
                    accounts: self
                        .agents
                        .connections
                        .iter()
                        .filter(|c| {
                            c.agent == *agent
                                && c.state != ConnectionState::Revoked
                                && !self.agents.disconnecting.contains(&c.connection_id)
                                && c.owner != Some(ConnectionOwner::Shared)
                        })
                        .map(|c| owned_account_name(c, workspace))
                        .collect(),
                })
                .collect(),
            error: self.agents.error.clone().or_else(|| self.error.clone()),
        }
    }
}
