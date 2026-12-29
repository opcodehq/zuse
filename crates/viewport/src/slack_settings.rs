//! Slack settings: connect Slack, then choose the repository and the agent
//! new Slack threads use. The host owns authentication and OAuth, and may
//! lend the app's model picker for the agent row.
use crate::{
    cloud_repositories::{Owner, Request},
    cloud_settings::kit,
    palette,
    privacy::SensitiveText,
    settings_style as s,
    tooltip::TooltipExt as _,
};
use gpui::{prelude::*, *};
use serde_json::{Value, json};
use std::collections::HashMap;
use zuse_protocol::{
    cloud_catalog::CloudAgentCatalog,
    methods,
    slack::{Connection, PendingConnection},
};

/// Shown while settings re-check the connection after a failed action.
const CHECKING: &str = "Checking the current connection…";
const CONTROL_WIDTH: f32 = 240.;

/// The agent and model new Slack threads run on. An empty model is the
/// agent's default.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentChoice {
    pub agent: String,
    pub model: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Menu {
    Repository,
    Agent,
}

/// See [`SlackPanel::summary`].
#[derive(Clone, Debug)]
pub struct SlackPanelSummary {
    /// The connections list arrived and nothing is in flight.
    pub loaded: bool,
    pub repositories: Vec<String>,
    pub agents: Vec<String>,
    pub choice: Option<AgentChoice>,
    pub connections: usize,
    /// Connections whose Slack permissions are out of date.
    pub needs_reconnect: usize,
    /// "Connect Slack" is on the panel (no Slack workspace linked yet).
    pub connect_shown: bool,
    pub connect_enabled: bool,
    /// Why Connect is disabled, as the row's note says.
    pub blocker: Option<&'static str>,
    pub error: Option<String>,
    pub notice: Option<String>,
}

pub struct SlackPanel {
    owner: Option<Owner>,
    workspace_name: Option<String>,
    next: u64,
    pending: HashMap<u64, (&'static str, Owner)>,
    connections: Vec<Connection>,
    pending_links: Vec<PendingConnection>,
    projects: Vec<Value>,
    catalog: Option<CloudAgentCatalog>,
    project: Option<String>,
    choice: Option<AgentChoice>,
    menu: Option<Menu>,
    error: Option<String>,
    notice: Option<String>,
    loaded: bool,
    execution_available: bool,
    confirm: Option<(String, String)>,
    /// The connection (team, Slack user) whose "…" menu is open.
    connection_menu: Option<(String, String)>,
    /// The connection a Reconnect is finishing for in the browser.
    reconnecting: Option<(String, String)>,
    /// The host's model picker, bound to [`Self::choice`]. Without one the
    /// agent row lists the server's catalog itself.
    agent_picker: Option<AnyView>,
    /// Re-reads Slack settings while a sign-in is finishing in the browser,
    /// so its confirmation shows up here without a manual refresh.
    awaiting_browser: Option<gpui::Task<()>>,
}
impl EventEmitter<Request> for SlackPanel {}
impl SlackPanel {
    pub fn new(_window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self {
            owner: None,
            workspace_name: None,
            next: 0,
            pending: HashMap::new(),
            connections: vec![],
            pending_links: vec![],
            projects: vec![],
            catalog: None,
            project: None,
            choice: None,
            menu: None,
            error: None,
            notice: None,
            loaded: false,
            execution_available: false,
            confirm: None,
            connection_menu: None,
            reconnecting: None,
            agent_picker: None,
            awaiting_browser: None,
        }
    }
    /// Slack follows the workspace the app is in, like the rest of Settings.
    pub fn bind_owner(&mut self, owner: Option<Owner>, cx: &mut Context<Self>) {
        if self.owner == owner {
            return;
        }
        for id in self.pending.keys() {
            cx.emit(Request::Cancel { id: *id });
        }
        self.pending.clear();
        self.awaiting_browser = None;
        self.workspace_name = None;
        self.connections.clear();
        self.pending_links.clear();
        self.projects.clear();
        self.catalog = None;
        self.project = None;
        self.choice = None;
        self.menu = None;
        self.confirm = None;
        self.connection_menu = None;
        self.reconnecting = None;
        self.error = None;
        self.notice = None;
        self.loaded = false;
        self.execution_available = false;
        self.owner = owner;
        cx.notify();
    }
    /// Lend the app's model picker to the agent row (see [`Self::choice`]).
    pub fn set_agent_picker(&mut self, picker: Option<AnyView>, cx: &mut Context<Self>) {
        self.agent_picker = picker;
        cx.notify();
    }
    /// What the panel shows right now: the desktop release gate asserts on
    /// it instead of the server's answer.
    pub fn summary(&self) -> SlackPanelSummary {
        let has_agents = self
            .catalog
            .as_ref()
            .is_some_and(|c| c.providers.iter().any(|p| !p.models.is_empty()));
        let blocker = connect_blocker(
            self.execution_available,
            !self.projects.is_empty(),
            has_agents,
            self.choice.is_some(),
        );
        let busy = !self.pending.is_empty();
        SlackPanelSummary {
            loaded: self.loaded && !busy,
            repositories: self
                .projects
                .iter()
                .filter_map(|p| p["displayName"].as_str().or(p["projectId"].as_str()))
                .map(str::to_owned)
                .collect(),
            agents: self
                .catalog
                .iter()
                .flat_map(|catalog| catalog.providers.iter())
                .filter(|provider| !provider.models.is_empty())
                .map(|provider| provider.name.clone())
                .collect(),
            choice: self.choice.clone(),
            connections: self.connections.len(),
            needs_reconnect: self
                .connections
                .iter()
                .filter(|c| c.needs_reconnect)
                .count(),
            connect_shown: self.connections.is_empty(),
            connect_enabled: self.connections.is_empty() && !busy && blocker.is_none(),
            blocker,
            error: self.error.clone(),
            notice: self.notice.clone(),
        }
    }
    /// The agent and model new Slack threads use, once known.
    pub fn choice(&self) -> Option<&AgentChoice> {
        self.choice.as_ref()
    }
    /// The agent picked in the host's picker. Saved right away when Slack
    /// is already connected.
    pub fn set_agent_choice(&mut self, choice: AgentChoice, cx: &mut Context<Self>) {
        if self.choice.as_ref() == Some(&choice) {
            return;
        }
        self.choice = Some(choice);
        self.menu = None;
        self.save(cx);
        cx.notify();
    }
    pub fn interrupted(&mut self, cx: &mut Context<Self>) {
        self.pending.clear();
        // Stay "loaded" so render does not auto-refresh and wipe this message;
        // the user refreshes explicitly.
        self.loaded = true;
        self.error = Some("Connection interrupted. Refresh Slack settings.".into());
        cx.notify();
    }
    fn call(
        &mut self,
        kind: &'static str,
        method: &'static str,
        mut params: Value,
        cx: &mut Context<Self>,
    ) {
        let Some(owner) = self.owner.clone() else {
            return;
        };
        if !self.pending.is_empty() {
            return;
        }
        params["expectedAccountId"] = json!(owner.0);
        params["expectedOrganizationId"] = json!(owner.1);
        self.next += 1;
        self.pending.insert(self.next, (kind, owner));
        cx.emit(Request::Call {
            id: self.next,
            method,
            params,
        });
    }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        self.loaded = true;
        self.call("list", methods::SLACK_CONNECTIONS, json!({}), cx);
    }
    /// Existing Slack links start new threads with the current choices.
    fn save(&mut self, cx: &mut Context<Self>) {
        if self.connections.is_empty() {
            return;
        }
        let (Some(project), Some(choice)) = (self.project.clone(), self.choice.clone()) else {
            return;
        };
        self.call(
            "update",
            methods::SLACK_UPDATE,
            json!({"projectId":project,"agent":choice.agent,"model":choice.model}),
            cx,
        );
    }
    fn connect(&mut self, cx: &mut Context<Self>) {
        let (Some(project), Some(choice)) = (self.project.clone(), self.choice.clone()) else {
            return;
        };
        self.call(
            "connect",
            methods::SLACK_CONNECT,
            json!({"projectId":project,"agent":choice.agent,"model":choice.model}),
            cx,
        );
    }
    /// Sign in to Slack again for a linked member, keeping its repository,
    /// agent and model. The server applies it without a Confirm step.
    fn reconnect(&mut self, team: String, user: String, cx: &mut Context<Self>) {
        let Some(connection) = self
            .connections
            .iter()
            .find(|c| c.team_id == team && c.slack_user_id == user)
        else {
            return;
        };
        let params = json!({"projectId":connection.project_id,"agent":connection.agent,"model":connection.model});
        self.connection_menu = None;
        self.confirm = None;
        self.reconnecting = Some((team, user));
        self.call("reconnect", methods::SLACK_CONNECT, params, cx);
    }
    pub fn receive(&mut self, id: u64, result: Result<Value, String>, cx: &mut Context<Self>) {
        let Some((kind, owner)) = self.pending.remove(&id) else {
            return;
        };
        if self.owner.as_ref() != Some(&owner) {
            return;
        }
        let result = result.and_then(|value| {
            if value["accountId"].as_str() != Some(&owner.0)
                || value["organizationId"].as_str() != owner.1.as_deref()
            {
                return Err("Your workspace changed. Refresh Slack settings.".into());
            }
            Ok(value["data"].clone())
        });
        match result {
            Err(error) => {
                if kind == "reconnect" {
                    self.reconnecting = None;
                }
                if kind != "list" {
                    // Refresh first: it clears `error`, and the failed action's
                    // message must survive it.
                    self.refresh(cx);
                    self.notice = Some(CHECKING.into());
                }
                self.error = Some(error_text(&error));
            }
            Ok(data) if kind == "list" => {
                if !zuse_protocol::slack::settings_scope_matches(&data, &scope(&owner)) {
                    self.error =
                        Some("Slack returned an invalid workspace. Refresh to retry.".into());
                    cx.notify();
                    return;
                }
                let parsed: Result<Vec<Connection>, _> =
                    serde_json::from_value(data["connections"].clone());
                let catalog: Result<CloudAgentCatalog, _> =
                    serde_json::from_value(data["catalog"].clone());
                match (parsed, catalog, data["projects"].as_array()) {
                    (Ok(connections), Ok(catalog), Some(projects)) => {
                        // The check after a failed action is done; its result is
                        // now on screen.
                        if self.notice.as_deref() == Some(CHECKING) {
                            self.notice = None;
                        }
                        self.workspace_name = data["workspaces"]
                            .as_array()
                            .and_then(|all| all.iter().find(|w| w["id"] == data["workspaceId"]))
                            .and_then(|w| w["name"].as_str())
                            .map(str::to_owned);
                        self.execution_available =
                            data["executionAvailable"].as_bool() == Some(true);
                        self.pending_links =
                            serde_json::from_value(data["pending"].clone()).unwrap_or_default();
                        self.projects = ready_projects(projects);
                        let settled = settle(
                            &self.projects,
                            &catalog,
                            &connections,
                            self.project.take(),
                            self.choice.take(),
                        );
                        self.project = settled.0;
                        self.choice = settled.1;
                        self.connections = connections;
                        self.catalog = Some(catalog);
                    }
                    _ => {
                        self.error = Some(
                            "Slack settings returned an invalid response. Refresh to retry.".into(),
                        )
                    }
                }
            }
            Ok(data) if kind == "connect" || kind == "reconnect" => {
                if let Some(url) = data["url"].as_str().filter(|u| safe_oauth_url(u)) {
                    cx.open_url(url);
                    self.notice = Some(if kind == "reconnect" {
                        "Finish in the browser. This updates when Slack is done.".into()
                    } else {
                        "Finish in the browser, then come back and confirm the connection here."
                            .into()
                    });
                    self.await_browser_sign_in(cx);
                } else {
                    self.reconnecting = None;
                    self.error = Some("Slack returned an invalid sign-in link.".into());
                }
            }
            Ok(data) if kind == "confirm" => {
                self.notice = Some(if data["confirmed"] == true {
                    "Slack connected. Mention Zuse in a channel or message it to start a task."
                        .into()
                } else {
                    "Slack sign-in declined. Nothing was connected.".into()
                });
                self.refresh(cx);
            }
            Ok(_) if kind == "update" => {
                self.notice = None;
                self.refresh(cx);
            }
            Ok(_) => {
                self.confirm = None;
                self.notice = Some("Slack disconnected.".into());
                self.refresh(cx);
            }
        }
        cx.notify();
    }
    /// Poll the server until the browser sign-in arrives as a pending
    /// confirmation or, for a reconnect, the connection's permissions are
    /// current (or ten minutes pass, the sign-in's own expiry).
    fn await_browser_sign_in(&mut self, cx: &mut Context<Self>) {
        let waiting_for = self.pending_links.len();
        self.awaiting_browser = Some(cx.spawn(async move |this, cx| {
            for _ in 0..200 {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(3))
                    .await;
                let more = this.update(cx, |this, cx| {
                    if this.pending_links.len() > waiting_for {
                        this.reconnecting = None;
                        return false;
                    }
                    if this.reconnect_finished() {
                        this.reconnecting = None;
                        this.notice = Some("Slack reconnected.".into());
                        cx.notify();
                        return false;
                    }
                    if this.pending.is_empty() {
                        this.call("list", methods::SLACK_CONNECTIONS, json!({}), cx);
                    }
                    true
                });
                if !matches!(more, Ok(true)) {
                    break;
                }
            }
            let _ = this.update(cx, |this, _| {
                this.awaiting_browser = None;
                this.reconnecting = None;
            });
        }));
    }
    /// The reconnect in progress was for out-of-date permissions, and the
    /// latest list shows them current.
    fn reconnect_finished(&self) -> bool {
        let Some((team, user)) = &self.reconnecting else {
            return false;
        };
        reconnect_done(&self.connections, team, user)
    }
    fn project_label(&self, id: &str) -> Option<String> {
        self.projects
            .iter()
            .find(|p| p["projectId"] == id)
            .and_then(|p| p["displayName"].as_str().or(p["projectId"].as_str()))
            .map(str::to_owned)
    }
    fn agent_label(&self) -> String {
        let Some(choice) = &self.choice else {
            return "Choose agent".into();
        };
        choice_label(self.catalog.as_ref(), choice)
    }
}

/// The workspace a settings reply must describe for `owner`.
fn scope(owner: &Owner) -> String {
    owner
        .1
        .as_ref()
        .map(|id| format!("organization:{id}"))
        .unwrap_or_else(|| "personal".into())
}

/// Whether the listed connection for `team` and `user` has current Slack
/// permissions. A connection that left the list is not "done".
fn reconnect_done(connections: &[Connection], team: &str, user: &str) -> bool {
    connections
        .iter()
        .find(|c| c.team_id == team && c.slack_user_id == user)
        .is_some_and(|c| !c.needs_reconnect)
}

/// Projects new Slack threads can start on.
fn ready_projects(projects: &[Value]) -> Vec<Value> {
    projects
        .iter()
        .filter(|p| zuse_protocol::slack::project_ready(p))
        .cloned()
        .collect()
}

/// The repository and agent to show after a reply. A saved Slack link's
/// settings win, since they are what new threads use; then what the member
/// already picked here; then the first repository and default agent.
fn settle(
    projects: &[Value],
    catalog: &CloudAgentCatalog,
    connections: &[Connection],
    project: Option<String>,
    choice: Option<AgentChoice>,
) -> (Option<String>, Option<AgentChoice>) {
    let saved = connections.first();
    let available = |id: &str| projects.iter().any(|p| p["projectId"] == id);
    let project = saved
        .map(|c| c.project_id.clone())
        .or(project)
        .filter(|id| available(id))
        .or_else(|| {
            projects
                .first()
                .and_then(|p| p["projectId"].as_str())
                .map(str::to_owned)
        });
    let choice = saved
        .map(|c| AgentChoice {
            agent: c.agent.clone(),
            model: c.model.clone(),
        })
        .or(choice)
        .or_else(|| default_choice(catalog));
    (project, choice)
}

/// The catalog's first agent on its default model.
fn default_choice(catalog: &CloudAgentCatalog) -> Option<AgentChoice> {
    let provider = catalog.providers.iter().find(|p| !p.models.is_empty())?;
    let model = provider
        .models
        .iter()
        .find(|m| m.id == provider.default_model)
        .unwrap_or(&provider.models[0]);
    Some(AgentChoice {
        agent: String::from(provider.id),
        model: model.id.clone(),
    })
}

fn choice_label(catalog: Option<&CloudAgentCatalog>, choice: &AgentChoice) -> String {
    // Older Slack links saved Claude Code as `claude`.
    let agent = if choice.agent == "claude" {
        "claude-code"
    } else {
        choice.agent.as_str()
    };
    let provider = catalog.and_then(|c| c.providers.iter().find(|p| String::from(p.id) == agent));
    let model = provider
        .and_then(|p| p.resolve_model(&choice.model))
        .map(|m| m.label.clone());
    match (provider, model) {
        (_, Some(model)) => model,
        (Some(provider), None) if choice.model.is_empty() => provider.name.clone(),
        _ if !choice.model.is_empty() => choice.model.clone(),
        (Some(provider), None) => provider.name.clone(),
        (None, None) => agent.to_owned(),
    }
}

/// What to do before Slack can connect, in one short line.
fn connect_blocker(
    available: bool,
    has_projects: bool,
    has_agents: bool,
    has_choice: bool,
) -> Option<&'static str> {
    if !available {
        Some("Slack tasks aren't available in this workspace.")
    } else if !has_projects {
        Some("Connect a repository to Cloud first.")
    } else if !has_agents {
        Some("Connect an agent or add credits first.")
    } else if !has_choice {
        Some("Choose an agent first.")
    } else {
        None
    }
}

/// Server refusals as one short line the member can act on.
fn error_text(error: &str) -> String {
    let codes = [
        (
            "slack_project_not_ready",
            "That repository can't start Slack tasks yet. Choose another.",
        ),
        (
            "launch_no_agent_connected",
            "Connect an agent or add credits first.",
        ),
        (
            "launch_agent_not_connected",
            "That agent isn't connected. Choose another.",
        ),
        (
            "launch_model_unavailable",
            "That model isn't available. Choose another.",
        ),
        (
            "slack_model_unavailable",
            "That model isn't available. Choose another.",
        ),
        (
            "workspace_admin_required",
            "A workspace admin must connect Slack first.",
        ),
        (
            "slack_team_bound_to_another_workspace",
            "That Slack workspace is connected to another Zuse workspace.",
        ),
    ];
    codes
        .iter()
        .find(|(code, _)| error.contains(code))
        .map(|(_, text)| (*text).to_owned())
        .unwrap_or_else(|| error.to_owned())
}

fn safe_oauth_url(value: &str) -> bool {
    url::Url::parse(value).is_ok_and(|url| {
        url.scheme() == "https"
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.path() == "/slack/oauth/start"
            && url.fragment().is_none()
    })
}

/// One settings row: a title with its help behind an info glyph, an
/// optional one-line note, and the control on the right.
fn row(
    first: bool,
    title: impl Into<SharedString>,
    tip: impl Into<SharedString>,
    note: Option<AnyElement>,
    control: impl IntoElement,
) -> Div {
    s::row(first)
        .flex_nowrap()
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(kit::title_with_tip(title, tip))
                .when_some(note, |v, note| v.child(note)),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(control),
        )
}

impl SlackPanel {
    /// A select anchored under its trigger, like every other settings select.
    fn select(
        &self,
        menu: Menu,
        label: String,
        enabled: bool,
        options: Vec<(String, String, String, bool)>,
        choose: fn(&mut Self, String, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = match menu {
            Menu::Repository => "slack-repository",
            Menu::Agent => "slack-agent",
        };
        let open = enabled && self.menu == Some(menu);
        let mut select = div().relative().flex_none().child(
            kit::select_trigger(id, label, open)
                .w(px(CONTROL_WIDTH))
                .when(!enabled, |v| v.opacity(0.45).cursor_default())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if enabled {
                        this.menu = (this.menu != Some(menu)).then_some(menu);
                        cx.notify();
                    }
                })),
        );
        if !open {
            return select.into_any_element();
        }
        let mut list = kit::menu_surface()
            .id(SharedString::from(format!("{id}-menu")))
            .role(Role::Menu)
            .w(px(CONTROL_WIDTH))
            .max_h(px(320.))
            .overflow_y_scroll();
        for (index, (value, title, group, selected)) in options.into_iter().enumerate() {
            if !group.is_empty() {
                list = list.child(
                    div()
                        .px(px(8.))
                        .pt(px(if index == 0 { 2. } else { 8. }))
                        .pb(px(2.))
                        .child(s::description_text(group)),
                );
            }
            list = list.child(
                kit::select_option((id, index), title, "", selected).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.menu = None;
                        if !selected {
                            choose(this, value.clone(), cx);
                        }
                        cx.notify();
                    },
                )),
            );
        }
        let dismiss = cx.entity().downgrade();
        let list = list.on_mouse_down_out(move |_, _, cx| {
            let _ = dismiss.update(cx, |this, cx| {
                this.menu = None;
                cx.notify();
            });
        });
        select = select.child(
            div().absolute().bottom_0().right_0().size_0().child(
                deferred(
                    anchored()
                        .anchor(Anchor::TopRight)
                        .offset(point(px(0.), px(4.)))
                        .snap_to_window_with_margin(px(8.))
                        .child(list),
                )
                .priority(4),
            ),
        );
        select.into_any_element()
    }

    fn slack_rows(&self, blocker: Option<&'static str>, cx: &mut Context<Self>) -> Vec<Div> {
        let busy = !self.pending.is_empty();
        let mut rows = Vec::new();
        // A finished Slack sign-in only links after it is confirmed here, so a
        // leaked sign-in link cannot attach someone else's Slack user.
        for (index, link) in self.pending_links.iter().enumerate() {
            let who = link
                .slack_user_name
                .clone()
                .unwrap_or_else(|| link.slack_user_id.clone());
            let (accept, decline) = (link.pending_id.clone(), link.pending_id.clone());
            rows.push(row(
                rows.is_empty(),
                format!("Confirm {who}"),
                "Tasks from this Slack user will use this workspace's repositories and cloud usage.",
                Some(s::description_text(link.team_name.clone()).into_any_element()),
                div()
                    .flex()
                    .gap(px(6.))
                    .child(kit::quiet_button(("slack-decline", index), "Decline").on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.call(
                                "confirm",
                                methods::SLACK_CONFIRM,
                                json!({"pendingId":decline,"accept":false}),
                                cx,
                            )
                        }),
                    ))
                    .child(
                        kit::primary_button(("slack-accept", index), "Confirm", !busy).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.call(
                                    "confirm",
                                    methods::SLACK_CONFIRM,
                                    json!({"pendingId":accept,"accept":true}),
                                    cx,
                                )
                            }),
                        ),
                    ),
            ));
        }
        for (index, connection) in self.connections.iter().enumerate() {
            let key = (connection.team_id.clone(), connection.slack_user_id.clone());
            let confirm = self.confirm.as_ref() == Some(&key);
            let note = if connection.needs_reconnect {
                kit::status("Needs updated permissions", kit::Tone::Attention).into_any_element()
            } else {
                s::description_text("Connected").into_any_element()
            };
            let mut controls = div().flex().items_center().gap(px(6.));
            if confirm {
                let (team, user) = key.clone();
                controls = controls.child(
                    kit::quiet_button(("slack-disconnect", index), "Confirm disconnect").on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.call(
                                "disconnect",
                                methods::SLACK_DISCONNECT,
                                json!({"teamId":team,"slackUserId":user}),
                                cx,
                            );
                        }),
                    ),
                );
            } else if connection.needs_reconnect {
                let (team, user) = key.clone();
                let enabled = !busy;
                controls = controls.child(
                    kit::primary_button(("slack-reconnect", index), "Reconnect", enabled)
                        .tip("Grant the Slack permissions Zuse added. Your settings stay.")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if enabled {
                                this.reconnect(team.clone(), user.clone(), cx);
                            }
                        })),
                );
            }
            controls = controls.child(self.connection_menu(index, key, busy, cx));
            rows.push(row(
                rows.is_empty(),
                connection.team_name.clone(),
                "Each member connects their own Slack account. Threads already started keep their settings.",
                Some(note),
                controls,
            ));
        }
        if self.connections.is_empty() {
            let enabled = !busy && blocker.is_none();
            rows.push(row(
                rows.is_empty(),
                "Slack workspace",
                "Mention Zuse in a channel or message it to start a cloud task. Results reply in the thread.",
                blocker
                    .filter(|_| self.loaded && !busy)
                    .map(|text| s::description_text(text).into_any_element()),
                kit::primary_button(
                    "slack-connect",
                    if busy { "Working…" } else { "Connect Slack" },
                    enabled,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if enabled {
                        this.connect(cx);
                    }
                })),
            ));
        }
        rows
    }
}

impl SlackPanel {
    /// A connection's "…" menu: Reconnect (any time, to repair it) and
    /// Disconnect, which asks again on the row.
    fn connection_menu(
        &self,
        index: usize,
        key: (String, String),
        busy: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let open = !busy && self.connection_menu.as_ref() == Some(&key);
        let toggle = key.clone();
        let mut trigger = div().id(("slack-connection-menu", index)).relative().child(
            kit::icon_button(
                ("slack-connection-more", index),
                "more-horizontal",
                "Slack connection options",
                busy,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.connection_menu =
                    (this.connection_menu.as_ref() != Some(&toggle)).then(|| toggle.clone());
                cx.notify();
            })),
        );
        if !open {
            return trigger;
        }
        let (reconnect, disconnect) = (key.clone(), key);
        let menu = kit::menu_surface()
            .id(("slack-connection-menu-list", index))
            .role(Role::Menu)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.connection_menu = None;
                cx.notify();
            }))
            .child(
                kit::menu_item(
                    ("slack-menu-reconnect", index),
                    "restart",
                    "Reconnect",
                    false,
                )
                .tip("Sign in to Slack again. Your settings stay.")
                .on_click(cx.listener(move |this, _, _, cx| {
                    let (team, user) = reconnect.clone();
                    this.reconnect(team, user, cx);
                    cx.notify();
                })),
            )
            .child(
                kit::menu_item(
                    ("slack-menu-disconnect", index),
                    "close",
                    "Disconnect",
                    true,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.connection_menu = None;
                    this.confirm = Some(disconnect.clone());
                    cx.notify();
                })),
            );
        trigger = trigger.child(
            div()
                .absolute()
                .right(px(0.))
                .top(relative(1.))
                .child(deferred(
                    anchored()
                        .anchor(Anchor::TopRight)
                        .offset(point(px(0.), px(4.)))
                        .snap_to_window_with_margin(px(8.))
                        .child(menu),
                )),
        );
        trigger
    }
}

impl Render for SlackPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.loaded && self.owner.is_some() {
            self.refresh(cx);
        }
        let busy = !self.pending.is_empty();
        let has_agents = self
            .catalog
            .as_ref()
            .is_some_and(|c| c.providers.iter().any(|p| !p.models.is_empty()));
        let blocker = connect_blocker(
            self.execution_available,
            !self.projects.is_empty(),
            has_agents,
            self.choice.is_some(),
        );
        let mut rows = self.slack_rows(blocker, cx);

        let project_label = self
            .project
            .as_deref()
            .and_then(|id| self.project_label(id))
            .unwrap_or_else(|| {
                if self.projects.is_empty() {
                    "No repositories".into()
                } else {
                    "Choose repository".into()
                }
            });
        let projects = self
            .projects
            .iter()
            .filter_map(|p| {
                let id = p["projectId"].as_str()?.to_owned();
                let label = p["displayName"].as_str().unwrap_or(&id).to_owned();
                let selected = self.project.as_deref() == Some(id.as_str());
                Some((id, label, String::new(), selected))
            })
            .collect::<Vec<_>>();
        let repository = self.select(
            Menu::Repository,
            project_label,
            !busy && !projects.is_empty(),
            projects,
            |this, id, cx| {
                this.project = Some(id);
                this.save(cx);
            },
            cx,
        );
        rows.push(row(
            rows.is_empty(),
            "Repository",
            "New Slack threads start a cloud chat on this repository.",
            (self.loaded && self.projects.is_empty()).then(|| {
                s::description_text("Connect a repository to Cloud above.").into_any_element()
            }),
            repository,
        ));

        let agent = match &self.agent_picker {
            Some(picker) => div()
                .w(px(CONTROL_WIDTH))
                .when(busy, |v| v.opacity(0.6))
                .child(picker.clone())
                .into_any_element(),
            None => {
                let mut options = Vec::new();
                for provider in self.catalog.iter().flat_map(|c| &c.providers) {
                    for (index, model) in provider.models.iter().enumerate() {
                        let value = json!([String::from(provider.id), model.id]).to_string();
                        let selected = self.choice.as_ref().is_some_and(|c| {
                            c.agent == String::from(provider.id) && c.model == model.id
                        });
                        let group = if index == 0 {
                            provider.name.clone()
                        } else {
                            String::new()
                        };
                        options.push((value, model.label.clone(), group, selected));
                    }
                }
                self.select(
                    Menu::Agent,
                    self.agent_label(),
                    !busy && has_agents,
                    options,
                    |this, value, cx| {
                        if let Ok((agent, model)) = serde_json::from_str::<(String, String)>(&value)
                        {
                            this.set_agent_choice(AgentChoice { agent, model }, cx);
                        }
                    },
                    cx,
                )
            }
        };
        rows.push(row(
            false,
            "Agent",
            "Your connected agents and Zuse credit models. New Slack threads run on this one.",
            (self.loaded && self.catalog.is_some() && !has_agents).then(|| {
                s::description_text("Connect an agent or add credits first.").into_any_element()
            }),
            agent,
        ));

        let mut card = div().flex().flex_col();
        for row in rows {
            card = card.child(row);
        }
        let tip = match &self.workspace_name {
            Some(name) => format!(
                "Start cloud tasks from Slack in {name}. Switch workspaces to connect Slack to another one."
            ),
            None => "Start cloud tasks from a Slack mention or direct message.".into(),
        };
        let refresh = kit::icon_button("slack-refresh", "refresh", "Refresh", busy)
            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
            .into_any_element();
        let mut body = div().flex().flex_col().gap(px(8.)).child(kit::section(
            "Slack",
            tip,
            Some(refresh),
            card,
        ));
        if let Some(error) = &self.error {
            body = body.child(
                div()
                    .px(px(4.))
                    .text_size(px(12.))
                    .text_color(s::destructive_text())
                    .child(SensitiveText::new(error.clone())),
            );
        }
        if let Some(notice) = &self.notice {
            body = body.child(div().px(px(4.)).child(kit::help(notice.clone())));
        }
        body.text_color(palette::rgb(crate::shell::TEXT))
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: gpui's glob would shadow `#[test]` with `gpui::test`.
    use super::{
        AgentChoice, CloudAgentCatalog, Connection, choice_label, connect_blocker, error_text,
        ready_projects, reconnect_done, settle,
    };
    use serde_json::{Value, json};
    use zuse_protocol::{HarnessId, Model, cloud_catalog::CloudAgentModels};

    fn model(id: &str, label: &str) -> Model {
        serde_json::from_value(json!({"id": id, "label": label})).unwrap()
    }
    fn catalog() -> CloudAgentCatalog {
        CloudAgentCatalog {
            providers: vec![
                CloudAgentModels {
                    id: HarnessId::Codex,
                    name: "Codex".into(),
                    default_model: "gpt".into(),
                    models: vec![model("mini", "Mini"), model("gpt", "GPT")],
                },
                CloudAgentModels {
                    id: HarnessId::Zuse,
                    name: "Zuse".into(),
                    default_model: String::new(),
                    models: vec![model("managed/sonnet", "Sonnet · credits")],
                },
            ],
        }
    }
    fn project(id: &str, state: &str) -> Value {
        json!({"projectId": id, "displayName": id, "state": state,
               "prepared": true, "supportsSlack": true})
    }

    #[test]
    fn connected_projects_are_offered() {
        // Production keeps every managed project `connected`; those rows must
        // be choosable.
        let rows = ready_projects(&[
            project("delulu", "connected"),
            json!({"projectId": "old", "state": "ready", "prepared": true, "supportsSlack": false}),
        ]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["projectId"], "delulu");
    }

    #[test]
    fn saved_link_settings_win_then_picks_then_defaults() {
        let projects = vec![project("a", "connected"), project("b", "connected")];
        let (project, choice) = settle(&projects, &catalog(), &[], None, None);
        assert_eq!(project.as_deref(), Some("a"));
        assert_eq!(
            choice,
            Some(AgentChoice {
                agent: "codex".into(),
                model: "gpt".into()
            })
        );
        let picked = AgentChoice {
            agent: "zuse".into(),
            model: "managed/sonnet".into(),
        };
        let (project, choice) = settle(
            &projects,
            &catalog(),
            &[],
            Some("b".into()),
            Some(picked.clone()),
        );
        assert_eq!(project.as_deref(), Some("b"));
        assert_eq!(choice, Some(picked.clone()));
        let saved = Connection {
            team_id: "T".into(),
            team_name: "Team".into(),
            slack_user_id: "U".into(),
            project_id: "a".into(),
            agent: "codex".into(),
            model: "mini".into(),
            needs_reconnect: false,
            missing_scopes: vec![],
        };
        let (project, choice) = settle(
            &projects,
            &catalog(),
            &[saved],
            Some("b".into()),
            Some(picked),
        );
        assert_eq!(project.as_deref(), Some("a"));
        assert_eq!(choice.unwrap().model, "mini");
        // A saved repository that can no longer launch falls back.
        let (project, _) = settle(&projects[1..], &catalog(), &[], Some("a".into()), None);
        assert_eq!(project.as_deref(), Some("b"));
    }

    #[test]
    fn labels_name_the_model_or_the_agent() {
        let c = catalog();
        let label = |agent: &str, model: &str| {
            choice_label(
                Some(&c),
                &AgentChoice {
                    agent: agent.into(),
                    model: model.into(),
                },
            )
        };
        assert_eq!(label("codex", "mini"), "Mini");
        assert_eq!(label("codex", ""), "Codex");
        assert_eq!(label("zuse", "managed/sonnet"), "Sonnet · credits");
        assert_eq!(label("claude", "sonnet-x"), "sonnet-x");
    }

    #[test]
    fn connect_explains_the_first_missing_step() {
        assert_eq!(
            connect_blocker(true, false, true, true),
            Some("Connect a repository to Cloud first.")
        );
        assert_eq!(
            connect_blocker(true, true, false, false),
            Some("Connect an agent or add credits first.")
        );
        assert_eq!(connect_blocker(true, true, true, true), None);
        assert!(connect_blocker(false, true, true, true).is_some());
    }

    #[test]
    fn refusal_codes_read_as_one_line() {
        assert_eq!(
            error_text("Cloud request failed: slack_project_not_ready"),
            "That repository can't start Slack tasks yet. Choose another."
        );
        assert_eq!(error_text("boom"), "boom");
    }

    #[test]
    fn reconnect_finishes_when_the_listed_link_has_current_permissions() {
        let link = |needs_reconnect| Connection {
            team_id: "T".into(),
            team_name: "Team".into(),
            slack_user_id: "U".into(),
            project_id: "a".into(),
            agent: "codex".into(),
            model: "mini".into(),
            needs_reconnect,
            missing_scopes: vec![],
        };
        let old: Connection = serde_json::from_value(json!({"teamId":"T","teamName":"Team","slackUserId":"U","projectId":"a","agent":"codex","model":"mini"})).unwrap();
        assert!(!old.needs_reconnect);
        assert!(!reconnect_done(&[link(true)], "T", "U"));
        assert!(reconnect_done(&[link(false)], "T", "U"));
        assert!(!reconnect_done(&[link(false)], "T", "OTHER"));
        assert!(!reconnect_done(&[], "T", "U"));
    }
}
