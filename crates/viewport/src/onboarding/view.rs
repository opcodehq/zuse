//! The onboarding page: the step's form on the left and a quiet panel on
//! the right, Back above the title, Skip beside the primary action. No
//! stepper; each step says what it sets up and why.
use super::flow::{Facts, Flow, Path, Step};
use crate::{
    assets::icon,
    cloud_repositories::{CloudPage, FirstChatRepository, RepositoryPanel, StartChat},
    cloud_settings::kit,
    input::TextInput,
    palette, settings_style as s,
    shell::{BG, BORDER, MUTED, TEXT, column, row},
    slack_settings::SlackPanel,
    workspace_team::TeamCard,
};
use gpui::{prelude::*, *};
use serde_json::Value;
use zuse_protocol::HarnessId;

/// What the host has to do on the flow's behalf.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Start the account's browser sign-in (`CLOUD_ACCOUNT_SIGN_IN`).
    SignIn,
    /// Turn an agent CLI on this computer on or off.
    SetLocalAgent { harness: HarnessId, enabled: bool },
    /// Pick a folder on this computer and add it as a project.
    AddFolder,
    /// Start connecting the Linear plugin.
    ConnectLinear,
    /// The flow is done (finished or skipped through). `pair_phone` asks the
    /// host to open Remote access next.
    Finished { pair_phone: bool },
}

/// The signed-in account, read from a `CLOUD_ACCOUNT_STATUS` value.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Account {
    pub signed_in: bool,
    pub name: Option<String>,
    pub email: Option<String>,
    /// A browser sign-in is waiting to be finished.
    pub signing_in: bool,
    pub error: Option<String>,
}

impl Account {
    pub fn from_status(status: &Value) -> Self {
        let user = &status["user"];
        let text = |value: &Value| {
            value
                .as_str()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
        };
        Self {
            signed_in: user["id"].is_string(),
            name: text(&user["name"]),
            email: text(&user["email"]),
            signing_in: status["login"].is_object(),
            error: text(&status["error"]),
        }
    }
    /// What the workspace name starts as: the person's name, else the part
    /// of their email before the `@`.
    pub fn workspace_suggestion(&self) -> String {
        self.name
            .clone()
            .or_else(|| {
                self.email
                    .as_deref()
                    .and_then(|e| e.split('@').next())
                    .filter(|v| !v.is_empty())
                    .map(str::to_owned)
            })
            .unwrap_or_default()
    }
}

/// An agent CLI the desktop found on this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalAgent {
    pub harness: HarnessId,
    pub name: String,
    pub installed: bool,
    pub enabled: bool,
    /// Whether its CLI is signed in; `None` when it runs without a login.
    pub signed_in: Option<bool>,
}

/// A first job to hand an agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StarterTask {
    pub title: &'static str,
    pub detail: &'static str,
    pub prompt: &'static str,
}

pub const STARTER_TASKS: [StarterTask; 4] = [
    StarterTask {
        title: "Explain this codebase",
        detail: "A tour of the main parts and how they fit together.",
        prompt: "Give me a tour of this repository: the main parts, how they fit together, and where to start reading.",
    },
    StarterTask {
        title: "Find and fix a bug",
        detail: "Track down a real bug, explain it and fix it with a test.",
        prompt: "Look for a real bug in this repository. Explain what goes wrong, then fix it and add a test that covers it.",
    },
    StarterTask {
        title: "Add missing tests",
        detail: "Cover an important part that has few tests today.",
        prompt: "Find an important part of this repository with little test coverage and add focused tests for it.",
    },
    StarterTask {
        title: "Bring the README up to date",
        detail: "Check setup and usage against the code and fix what's stale.",
        prompt: "Read the README and the code, then update the README so its setup and usage steps are accurate.",
    },
];

pub struct Onboarding {
    flow: Flow,
    desktop: bool,
    account: Account,
    team: Option<Entity<TeamCard>>,
    repositories: Option<Entity<RepositoryPanel>>,
    slack: Option<Entity<SlackPanel>>,
    local_agents: Option<Result<Vec<LocalAgent>, String>>,
    /// The project added from this computer, by name.
    folder: Option<String>,
    name: Entity<TextInput>,
    /// The name field has been filled in once, so later account changes
    /// never overwrite what was typed.
    name_seeded: bool,
    /// "Create my own workspace instead" was chosen over an invitation.
    create_own: bool,
    slack_open: bool,
    linear_started: bool,
    pair_phone: bool,
    task: usize,
    repository: Option<String>,
    announced: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Event> for Onboarding {}
impl EventEmitter<StartChat> for Onboarding {}

impl Onboarding {
    /// `desktop`: this computer's agents and folders can be set up here.
    pub fn new(desktop: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| {
            TextInput::new("Workspace name", window, cx).with_single_line_metrics(14., 20.)
        });
        let subscriptions = vec![
            cx.observe(&name, |_, _, cx| cx.notify()),
            cx.subscribe(&name, |this, _, _: &crate::input::Submitted, cx| {
                this.create_workspace(cx)
            }),
        ];
        Self {
            flow: Flow::default(),
            desktop,
            account: Account::default(),
            team: None,
            repositories: None,
            slack: None,
            local_agents: None,
            folder: None,
            name,
            name_seeded: false,
            create_own: false,
            slack_open: false,
            linear_started: false,
            pair_phone: false,
            task: 0,
            repository: None,
            announced: false,
            _subscriptions: subscriptions,
        }
    }

    pub fn facts(&self, cx: &App) -> Facts {
        let has_workspace = match &self.team {
            Some(team) => {
                let team = team.read(cx);
                // Without workspaces on this server nothing can be named, so
                // the required step never blocks.
                team.has_workspace() || !team.workspaces_available()
            }
            None => true,
        };
        Facts {
            desktop: self.desktop,
            signed_in: self.account.signed_in,
            has_workspace,
        }
    }
    pub fn step(&self) -> Step {
        self.flow.current()
    }
    pub fn flow(&self) -> &Flow {
        &self.flow
    }
    pub fn finished(&self) -> bool {
        self.flow.finished()
    }

    pub fn set_account(&mut self, status: &Value, cx: &mut Context<Self>) {
        let account = Account::from_status(status);
        if self.account != account {
            self.account = account;
            self.sync(cx);
        }
    }
    pub fn set_team(&mut self, team: Option<Entity<TeamCard>>, cx: &mut Context<Self>) {
        if self.team.as_ref().map(Entity::entity_id) == team.as_ref().map(Entity::entity_id) {
            return;
        }
        if let Some(team) = &team {
            self._subscriptions
                .push(cx.observe(team, |this, _, cx| this.sync(cx)));
        }
        self.team = team;
        self.sync(cx);
    }
    pub fn set_repositories(
        &mut self,
        panel: Option<Entity<RepositoryPanel>>,
        cx: &mut Context<Self>,
    ) {
        if self.repositories.as_ref().map(Entity::entity_id)
            == panel.as_ref().map(Entity::entity_id)
        {
            return;
        }
        if let Some(previous) = self.repositories.take() {
            previous.update(cx, |p, cx| p.set_onboarding_section(None, cx));
        }
        if let Some(panel) = &panel {
            self._subscriptions
                .push(cx.observe(panel, |_, _, cx| cx.notify()));
        }
        self.repositories = panel;
        self.sync(cx);
    }
    pub fn set_slack(&mut self, slack: Option<Entity<SlackPanel>>, cx: &mut Context<Self>) {
        self.slack = slack;
        cx.notify();
    }
    pub fn set_local_agents(
        &mut self,
        agents: Option<Result<Vec<LocalAgent>, String>>,
        cx: &mut Context<Self>,
    ) {
        if self.local_agents != agents {
            self.local_agents = agents;
            cx.notify();
        }
    }
    pub fn set_folder(&mut self, folder: Option<String>, cx: &mut Context<Self>) {
        if self.folder != folder {
            self.folder = folder;
            cx.notify();
        }
    }
    /// Reopens the flow at `slug` (a [`Step::slug`]), e.g. "Set up Cloud".
    pub fn open_at(&mut self, slug: Option<&str>, cx: &mut Context<Self>) {
        let step = slug.and_then(Step::from_slug).unwrap_or(Step::Repositories);
        self.flow.open_at(step);
        self.announced = false;
        self.sync(cx);
    }

    /// Re-reads what the account has, walks past finished steps, points the
    /// cloud panel at this step's section and announces the end once.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let facts = self.facts(cx);
        self.flow.sync(&facts);
        if self.flow.current() == Step::Workspace && !self.name_seeded {
            let suggestion = self.account.workspace_suggestion();
            if !suggestion.is_empty() {
                self.name_seeded = true;
                self.name
                    .update(cx, |input, cx| input.set_value(suggestion, cx));
            }
        }
        let section = match (self.flow.finished(), self.flow.current()) {
            (false, Step::Repositories) if self.flow.path() != Path::Local => {
                Some(CloudPage::Repositories)
            }
            (false, Step::CloudAgents) => Some(CloudPage::Agents),
            _ => None,
        };
        if let Some(panel) = &self.repositories {
            panel.update(cx, |p, cx| p.set_onboarding_section(section, cx));
        }
        if self.flow.finished() && !self.announced {
            self.announced = true;
            cx.emit(Event::Finished {
                pair_phone: self.pair_phone,
            });
        }
        cx.notify();
    }

    fn advance(&mut self, cx: &mut Context<Self>) {
        let facts = self.facts(cx);
        self.flow.advance(&facts);
        self.sync(cx);
    }
    fn back(&mut self, cx: &mut Context<Self>) {
        let facts = self.facts(cx);
        self.flow.back(&facts);
        self.sync(cx);
    }
    pub(crate) fn skip(&mut self, cx: &mut Context<Self>) {
        let facts = self.facts(cx);
        self.flow.skip(&facts);
        self.sync(cx);
    }
    /// Starts in local mode, for builds without an account to sign in to.
    pub fn start_locally(&mut self, cx: &mut Context<Self>) {
        self.use_locally(cx);
    }
    fn use_locally(&mut self, cx: &mut Context<Self>) {
        let facts = self.facts(cx);
        self.flow.use_locally(&facts);
        self.sync(cx);
    }

    fn create_workspace(&mut self, cx: &mut Context<Self>) {
        let Some(team) = self.team.clone() else {
            return;
        };
        let name = self.name.read(cx).value(cx);
        if name.trim().is_empty() {
            return;
        }
        self.flow.creating();
        team.update(cx, |team, cx| team.create_workspace(&name, cx));
        cx.notify();
    }
    fn join(&mut self, invitation: &str, cx: &mut Context<Self>) {
        let Some(team) = self.team.clone() else {
            return;
        };
        self.flow.joining();
        team.update(cx, |team, cx| team.accept_invitation(invitation, cx));
        cx.notify();
    }

    fn first_task_repositories(&self, cx: &App) -> Vec<FirstChatRepository> {
        if self.flow.path() == Path::Local {
            return Vec::new();
        }
        self.repositories
            .as_ref()
            .map(|p| p.read(cx).first_task_repositories())
            .unwrap_or_default()
    }
    /// Starts the chosen starter task on the chosen repository (the newest
    /// when none was picked) and finishes onboarding.
    pub(crate) fn start_first_task(&mut self, cx: &mut Context<Self>) {
        let repositories = self.first_task_repositories(cx);
        let repository = self
            .repository
            .as_ref()
            .and_then(|id| repositories.iter().find(|r| &r.project_id == id))
            .or(repositories.first())
            .cloned();
        let image = self
            .repositories
            .as_ref()
            .filter(|_| repository.is_some())
            .map(|p| p.read(cx).first_task_image())
            .unwrap_or_default();
        let task = STARTER_TASKS[self.task.min(STARTER_TASKS.len() - 1)];
        cx.emit(StartChat {
            repository,
            image,
            prompt: Some(task.prompt.to_owned()),
        });
        self.flow.finish();
        self.sync(cx);
    }

    /// The primary action's label and whether it can run now.
    fn primary(&self, cx: &App) -> (String, bool) {
        let setup = self
            .repositories
            .as_ref()
            .map(|p| p.read(cx).cloud_setup())
            .unwrap_or_default();
        match self.flow.current() {
            Step::SignIn if self.account.signing_in => ("Waiting for your browser…".into(), false),
            Step::SignIn => ("Sign in with your browser".into(), true),
            Step::Workspace => {
                let busy = self.team.as_ref().is_some_and(|t| t.read(cx).busy());
                match self.invitations(cx).first() {
                    Some(invitation) if !self.create_own => {
                        (format!("Join {}", invitation.workspace), !busy)
                    }
                    _ => (
                        if busy {
                            "Creating…".into()
                        } else {
                            "Create workspace".into()
                        },
                        !busy && !self.name.read(cx).value(cx).trim().is_empty(),
                    ),
                }
            }
            Step::Repositories => {
                if setup.repositories > 0 || self.folder.is_some() {
                    ("Continue".into(), true)
                } else {
                    ("Add one to continue".into(), false)
                }
            }
            Step::CloudAgents => {
                if setup.agents {
                    ("Continue".into(), true)
                } else {
                    ("Connect one to continue".into(), false)
                }
            }
            Step::FirstTask => ("Start task".into(), true),
            Step::LocalAgents | Step::Anywhere => ("Continue".into(), true),
        }
    }
    fn run_primary(&mut self, cx: &mut Context<Self>) {
        match self.flow.current() {
            Step::SignIn => cx.emit(Event::SignIn),
            Step::Workspace => match self.invitations(cx).first() {
                Some(invitation) if !self.create_own => {
                    let id = invitation.id.clone();
                    self.join(&id, cx)
                }
                _ => self.create_workspace(cx),
            },
            Step::FirstTask => self.start_first_task(cx),
            _ => self.advance(cx),
        }
    }
    fn invitations(&self, cx: &App) -> Vec<crate::workspace_team::Invitation> {
        self.team
            .as_ref()
            .map(|t| t.read(cx).invitations())
            .unwrap_or_default()
    }
}

// ---- rendering ----

fn title(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(24.))
        .line_height(px(30.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette::rgb(TEXT))
        .child(text.into())
}

fn lede(text: impl Into<SharedString>) -> Div {
    div()
        .max_w(px(440.))
        .text_size(px(13.))
        .line_height(px(19.))
        .text_color(palette::rgb(MUTED))
        .child(text.into())
}

fn note(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(12.))
        .line_height(px(17.))
        .text_color(palette::rgb(MUTED))
        .child(text.into())
}

fn error(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(12.))
        .line_height(px(17.))
        .text_color(s::destructive_text())
        .child(text.into())
}

fn link(id: impl Into<ElementId>, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .tab_index(0)
        .cursor_pointer()
        .text_size(px(12.))
        .text_color(palette::rgb(MUTED))
        .hover(|v| v.text_color(palette::rgb(TEXT)))
        .child(label)
}

fn done_mark(text: impl Into<SharedString>) -> Div {
    row()
        .gap(px(6.))
        .text_size(px(12.))
        .text_color(palette::rgb(TEXT))
        .child(icon("check-circle").size(px(14.)).text_color(kit::accent()))
        .child(text.into())
}

fn radio(selected: bool) -> Div {
    div()
        .flex_none()
        .size(px(14.))
        .rounded_full()
        .border_1()
        .border_color(if selected {
            kit::accent()
        } else {
            Hsla::from(palette::rgb(MUTED)).opacity(0.6)
        })
        .flex()
        .items_center()
        .justify_center()
        .when(selected, |v| {
            v.child(div().size(px(6.)).rounded_full().bg(kit::accent()))
        })
}

/// One inner card of rows, without a section title.
fn rows(children: Vec<AnyElement>) -> Div {
    s::frame().child(s::card().children(children))
}

impl Onboarding {
    fn sign_in_body(&self, cx: &mut Context<Self>) -> Div {
        column()
            .gap(px(14.))
            .when(self.account.signing_in, |v| {
                v.child(note(
                    "Finish signing in in your browser. This page continues by itself.",
                ))
            })
            .when_some(self.account.error.clone(), |v, e| v.child(error(e)))
            .child(
                link(
                    "onboarding-local",
                    "Use on this computer without an account",
                )
                .on_click(cx.listener(|this, _, _, cx| this.use_locally(cx))),
            )
    }

    fn workspace_body(&self, cx: &mut Context<Self>) -> Div {
        let Some(team) = self.team.as_ref() else {
            return column();
        };
        let (loaded, busy, failure) = {
            let team = team.read(cx);
            (
                team.workspace_choices_loaded(),
                team.busy(),
                team.error().map(str::to_owned),
            )
        };
        let invitations = self.invitations(cx);
        let mut body = column().gap(px(14.));
        if !loaded {
            return body.child(note("Checking for invitations…"));
        }
        if !invitations.is_empty() && !self.create_own {
            let mut list = Vec::new();
            for (index, invitation) in invitations.iter().enumerate() {
                let id = invitation.id.clone();
                let join = kit::primary_button(
                    SharedString::from(format!("onboarding-join-{}", invitation.id)),
                    "Join",
                    !busy,
                )
                .when(!busy, |b| {
                    b.on_click(cx.listener(move |this, _, _, cx| this.join(&id, cx)))
                });
                list.push(
                    kit::row_item(
                        index == 0,
                        Some(
                            crate::workspace_team::avatar(
                                &invitation.id,
                                &invitation.workspace,
                                28.,
                            )
                            .into_any_element(),
                        ),
                        invitation.workspace.clone(),
                        format!("Invited by {}", invitation.inviter),
                        (invitations.len() > 1).then(|| join.into_any_element()),
                    )
                    .into_any_element(),
                );
            }
            body = body.child(rows(list)).child(
                link("onboarding-create-own", "Create my own workspace instead").on_click(
                    cx.listener(|this, _, _, cx| {
                        this.create_own = true;
                        cx.notify();
                    }),
                ),
            );
        } else {
            body = body.child(
                column().gap(px(6.)).child(note("Workspace name")).child(
                    s::field()
                        .h(px(36.))
                        .max_w(px(420.))
                        .child(div().flex_1().child(self.name.clone())),
                ),
            );
            if !invitations.is_empty() {
                body = body.child(
                    link("onboarding-back-to-invites", "Join an invitation instead").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.create_own = false;
                            cx.notify();
                        }),
                    ),
                );
            }
        }
        body.when_some(failure, |v, e| v.child(error(e)))
    }

    fn local_agents_body(&self, cx: &mut Context<Self>) -> Div {
        let mut body = column().gap(px(12.));
        match &self.local_agents {
            None => body = body.child(note("Looking for agents on this computer…")),
            Some(Err(e)) => body = body.child(error(e.clone())),
            Some(Ok(agents)) => {
                let installed: Vec<&LocalAgent> = agents.iter().filter(|a| a.installed).collect();
                if installed.is_empty() {
                    body = body.child(note(
                        "No agent CLIs found yet. Install Claude Code, Codex or another agent, then turn it on in Settings → Agents.",
                    ));
                } else {
                    let mut list = Vec::new();
                    for (index, agent) in installed.iter().enumerate() {
                        let harness = agent.harness;
                        let enabled = agent.enabled;
                        let status = match agent.signed_in {
                            Some(true) => "Signed in on this computer",
                            Some(false) => "Installed · sign in from its CLI",
                            None => "Installed",
                        };
                        let id = String::from(harness);
                        list.push(
                            div()
                                .id(SharedString::from(format!("onboarding-agent-{id}")))
                                .cursor_pointer()
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(Event::SetLocalAgent {
                                        harness,
                                        enabled: !enabled,
                                    })
                                }))
                                .child(kit::row_item(
                                    index == 0,
                                    Some(
                                        icon(crate::shell::provider_icon(&id))
                                            .size(px(18.))
                                            .into_any_element(),
                                    ),
                                    agent.name.clone(),
                                    status,
                                    Some(
                                        s::toggle(
                                            SharedString::from(format!(
                                                "onboarding-agent-toggle-{id}"
                                            )),
                                            enabled,
                                            agent.name.clone(),
                                        )
                                        .into_any_element(),
                                    ),
                                ))
                                .into_any_element(),
                        );
                    }
                    body = body.child(rows(list));
                }
                let missing = agents.iter().filter(|a| !a.installed).count();
                if missing > 0 {
                    body = body.child(note(format!(
                        "{missing} more can be installed later from Settings → Agents."
                    )));
                }
            }
        }
        body
    }

    fn folder_row(&self, first: bool, cx: &mut Context<Self>) -> AnyElement {
        let trailing = match &self.folder {
            Some(name) => done_mark(format!("{name} added")).into_any_element(),
            None => kit::quiet_button("onboarding-add-folder", "Choose folder")
                .on_click(cx.listener(|_, _, _, cx| cx.emit(Event::AddFolder)))
                .into_any_element(),
        };
        kit::row_item(
            first,
            Some(kit::icon_tile("folder", 28.).into_any_element()),
            "Add a folder on this computer",
            "Agents work on it here, with your local tools.",
            Some(trailing),
        )
        .into_any_element()
    }

    fn repositories_body(&self, cx: &mut Context<Self>) -> Div {
        let mut body = column().gap(px(14.));
        if self.flow.path() != Path::Local
            && let Some(panel) = &self.repositories
        {
            body = body.child(panel.clone());
        }
        if self.desktop {
            body = body.child(rows(vec![self.folder_row(true, cx)]));
        }
        body
    }

    fn cloud_agents_body(&self) -> Div {
        let mut body = column().gap(px(14.));
        if let Some(panel) = &self.repositories {
            body = body.child(panel.clone());
        }
        body
    }

    fn anywhere_body(&self, cx: &mut Context<Self>) -> Div {
        let mut list = Vec::new();
        if crate::slack_settings::SHOW_SLACK_SETTINGS && self.slack.is_some() {
            list.push(
                kit::row_item(
                    true,
                    Some(kit::icon_tile("chat-round-line", 28.).into_any_element()),
                    "Slack",
                    "Mention Zuse in a channel to start a cloud task.",
                    Some(
                        kit::quiet_button(
                            "onboarding-slack",
                            if self.slack_open { "Hide" } else { "Set up" },
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.slack_open = !this.slack_open;
                            cx.notify();
                        }))
                        .into_any_element(),
                    ),
                )
                .into_any_element(),
            );
        }
        let linear = if self.linear_started {
            note("Finish in your browser").into_any_element()
        } else {
            kit::quiet_button("onboarding-linear", "Connect")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.linear_started = true;
                    cx.emit(Event::ConnectLinear);
                    cx.notify();
                }))
                .into_any_element()
        };
        list.push(
            kit::row_item(
                list.is_empty(),
                Some(
                    img("plugin-icons/linear.app")
                        .size(px(28.))
                        .rounded(px(7.))
                        .into_any_element(),
                ),
                "Linear",
                "Agents read and update your issues.",
                Some(linear),
            )
            .into_any_element(),
        );
        list.push(
            kit::row_item(
                false,
                Some(kit::icon_tile("dither-send", 28.).into_any_element()),
                "Phone",
                "Follow and answer your agents from the Zuse mobile app.",
                Some(
                    s::toggle(
                        "onboarding-phone",
                        self.pair_phone,
                        "Pair my phone after setup",
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.pair_phone = !this.pair_phone;
                        cx.notify();
                    }))
                    .into_any_element(),
                ),
            )
            .into_any_element(),
        );
        if !self.desktop {
            list.push(
                kit::row_item(
                    false,
                    Some(kit::icon_tile("dither-monitor", 28.).into_any_element()),
                    "Desktop app",
                    "Run agents on your own computer, with your local tools.",
                    Some(
                        kit::quiet_button("onboarding-desktop", "Download")
                            .on_click(|_, _, cx| cx.open_url("https://www.zuse.sh"))
                            .into_any_element(),
                    ),
                )
                .into_any_element(),
            );
        }
        column()
            .gap(px(14.))
            .child(rows(list))
            .when(self.pair_phone, |v| {
                v.child(note(
                    "Remote access opens when you finish, with a code to scan.",
                ))
            })
            .when_some(
                self.slack.clone().filter(|_| self.slack_open),
                |v, slack| v.child(slack),
            )
    }

    fn first_task_body(&self, cx: &mut Context<Self>) -> Div {
        let repositories = self.first_task_repositories(cx);
        let chosen = self
            .repository
            .clone()
            .filter(|id| repositories.iter().any(|r| &r.project_id == id))
            .or_else(|| repositories.first().map(|r| r.project_id.clone()));
        let mut body = column().gap(px(14.));
        if !repositories.is_empty() {
            let mut list = Vec::new();
            for (index, repository) in repositories.iter().take(5).enumerate() {
                let selected = chosen.as_deref() == Some(repository.project_id.as_str());
                let id = repository.project_id.clone();
                list.push(
                    div()
                        .id(SharedString::from(format!(
                            "onboarding-repo-{}",
                            repository.project_id
                        )))
                        .role(Role::RadioButton)
                        .aria_label(SharedString::from(repository.display_name.clone()))
                        .aria_selected(selected)
                        .tab_index(0)
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.repository = Some(id.clone());
                            cx.notify();
                        }))
                        .child(kit::row_item(
                            index == 0,
                            Some(icon("folder").size(px(14.)).into_any_element()),
                            repository.display_name.clone(),
                            "",
                            Some(radio(selected).into_any_element()),
                        ))
                        .into_any_element(),
                );
            }
            body = body.child(note("Repository")).child(rows(list));
        }
        let mut cards = Vec::new();
        for (index, task) in STARTER_TASKS.iter().enumerate() {
            let selected = index == self.task;
            cards.push(
                div()
                    .id(("onboarding-task", index))
                    .role(Role::RadioButton)
                    .aria_label(task.title)
                    .aria_selected(selected)
                    .tab_index(0)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.task = index;
                        cx.notify();
                    }))
                    .child(kit::row_item(
                        index == 0,
                        None,
                        task.title,
                        task.detail,
                        Some(radio(selected).into_any_element()),
                    ))
                    .into_any_element(),
            );
        }
        body.child(note("Task")).child(rows(cards))
    }

    fn heading(&self, cx: &App) -> (String, &'static str) {
        let setup = self
            .repositories
            .as_ref()
            .map(|p| p.read(cx).cloud_setup())
            .unwrap_or_default();
        match self.flow.current() {
            Step::SignIn => (
                "Sign in to Zuse".into(),
                "Your workspace, repositories and agents follow you to every computer and the browser.",
            ),
            Step::Workspace => match self.invitations(cx).first() {
                Some(invitation) if !self.create_own => (
                    format!("Join {}", invitation.workspace),
                    "You were invited. Join to work with your team's repositories and agents.",
                ),
                _ => (
                    "Name your workspace".into(),
                    "Your projects, repositories and agents live here. You can rename it any time.",
                ),
            },
            Step::LocalAgents => (
                "Agents on this computer".into(),
                "Turn on the agent CLIs you want to use. Their logins stay on this computer.",
            ),
            Step::Repositories if self.flow.path() == Path::Local => (
                "Add a project".into(),
                "Pick a folder on this computer for agents to work in.",
            ),
            Step::Repositories if !setup.github => (
                "Connect GitHub".into(),
                "Connect the GitHub account or organization your repositories live in.",
            ),
            Step::Repositories => (
                "Choose repositories".into(),
                "Agents can check out, commit to and open pull requests on the repositories you pick.",
            ),
            Step::CloudAgents => (
                "Bring your AI subscriptions".into(),
                "Cloud computers sign in with your own Claude, Codex or Grok account for this workspace. Logins on this computer aren't touched.",
            ),
            Step::Anywhere => (
                "Work from anywhere".into(),
                "Start and follow agents from the tools you already use.",
            ),
            Step::FirstTask => (
                "Give your agent its first job".into(),
                "Pick a starter task. It opens as a new chat you can edit before sending.",
            ),
        }
    }

    fn glyph(&self) -> &'static str {
        match self.flow.current() {
            Step::SignIn => "zuse-logo",
            Step::Workspace => "dither-cloud",
            Step::LocalAgents => "dither-term",
            Step::Repositories => "dither-branch",
            Step::CloudAgents => "dither-key",
            Step::Anywhere => "dither-plug",
            Step::FirstTask => "dither-send",
        }
    }

    fn footer(&self, cx: &mut Context<Self>) -> Div {
        let (label, enabled) = self.primary(cx);
        let step = self.flow.current();
        // Sign-in's skip is the quiet "without an account" link.
        let skip = step.skippable() && step != Step::SignIn;
        row()
            .gap(px(8.))
            .pt(px(8.))
            .child(
                kit::primary_button("onboarding-primary", label, enabled).when(enabled, |b| {
                    b.on_click(cx.listener(|this, _, _, cx| this.run_primary(cx)))
                }),
            )
            .when(skip, |v| {
                v.child(
                    kit::quiet_button("onboarding-skip", "Skip")
                        .on_click(cx.listener(|this, _, _, cx| this.skip(cx))),
                )
            })
    }

    /// The decorative half: the step's glyph on a soft wash.
    fn panel(&self) -> Div {
        div()
            .flex_1()
            .h_full()
            .min_w_0()
            .border_l_1()
            .border_color(palette::rgb(BORDER))
            .bg(linear_gradient(
                160.,
                linear_color_stop(kit::accent().opacity(0.10), 0.),
                linear_color_stop(Hsla::from(palette::rgb(BG)).opacity(0.), 0.7),
            ))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .size(px(132.))
                    .rounded(px(32.))
                    .bg(s::frame_bg())
                    .border_1()
                    .border_color(palette::rgb(BORDER))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        icon(self.glyph())
                            .size(px(56.))
                            .text_color(palette::rgb(TEXT)),
                    ),
            )
    }
}

impl Render for Onboarding {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (heading, summary) = self.heading(cx);
        let facts = self.facts(cx);
        let body = match self.flow.current() {
            Step::SignIn => self.sign_in_body(cx),
            Step::Workspace => self.workspace_body(cx),
            Step::LocalAgents => self.local_agents_body(cx),
            Step::Repositories => self.repositories_body(cx),
            Step::CloudAgents => self.cloud_agents_body(),
            Step::Anywhere => self.anywhere_body(cx),
            Step::FirstTask => self.first_task_body(cx),
        };
        let back = self.flow.can_go_back(&facts).then(|| {
            row()
                .id("onboarding-back")
                .role(Role::Button)
                .aria_label("Back")
                .tab_index(0)
                .cursor_pointer()
                .gap(px(4.))
                .text_size(px(12.))
                .text_color(palette::rgb(MUTED))
                .hover(|v| v.text_color(palette::rgb(TEXT)))
                .child(icon("arrow-left").size(px(13.)))
                .child("Back")
                .on_click(cx.listener(|this, _, _, cx| this.back(cx)))
        });
        let wide = window.viewport_size().width > px(900.);
        let form = column()
            .id("onboarding-form")
            .flex_none()
            .w(if wide { relative(0.55) } else { relative(1.) })
            .h_full()
            .overflow_y_scroll()
            .px(px(if wide { 64. } else { 28. }))
            .pt(px(56.))
            .pb(px(40.))
            .child(
                row()
                    .h(px(24.))
                    .justify_between()
                    .child(
                        icon("zuse-logo")
                            .size(px(20.))
                            .text_color(palette::rgb(TEXT)),
                    )
                    .children(back),
            )
            .child(
                column()
                    .max_w(px(560.))
                    .pt(px(48.))
                    .gap(px(20.))
                    .child(
                        column()
                            .gap(px(8.))
                            .child(title(heading))
                            .child(lede(summary)),
                    )
                    .child(body)
                    .child(self.footer(cx)),
            );
        div()
            .id("onboarding")
            .key_context("Onboarding")
            .role(Role::Dialog)
            .aria_label("Set up Zuse")
            .occlude()
            .size_full()
            .flex()
            .bg(palette::rgb(BG))
            .text_color(palette::rgb(TEXT))
            .child(form)
            .when(wide, |v| v.child(self.panel()))
    }
}
