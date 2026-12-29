//! The onboarding page: a centred form column on the left (logo and Sign
//! out above it; title, one or two lines of why, the step's content, one
//! dark primary button, then Back and Skip) and a decorative panel on the
//! right that hides on narrow windows. No stepper. The first task opens as
//! a dialog over the app instead.
use super::flow::{Facts, Flow, GithubIdentity, Path, Step};
use super::{art, look};
use crate::{
    assets::icon,
    cloud_repositories::{
        BaseBuild, CloudPage, FirstChatRepository, GithubLinkStep, GithubStep, PlanCheckout,
        RepositoryPanel, StartChat, StartSetupChat,
    },
    input::TextInput,
    palette, settings_style as s,
    shell::{BG, column, row},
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
    /// Bring projects and threads over from T3 Code.
    ImportT3,
    /// Start connecting the Linear plugin.
    ConnectLinear,
    /// Start connecting the Discord OAuth app.
    ConnectDiscord,
    /// Sign the account out (`CLOUD_ACCOUNT_SIGN_OUT`).
    SignOut,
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
    /// The heading it is listed under.
    pub group: &'static str,
    pub glyph: &'static str,
    pub title: &'static str,
    pub detail: &'static str,
    /// What comes back: "Write-up" or "Pull request".
    pub tag: &'static str,
    pub prompt: &'static str,
}

pub const STARTER_TASKS: [StarterTask; 6] = [
    StarterTask {
        group: "Get to know it",
        glyph: "folder-tree",
        title: "Explain this codebase",
        detail: "Maps the main parts, how they fit together and where to start reading.",
        tag: "Write-up",
        prompt: "Give me a tour of this repository: the main parts, how they fit together, and where to start reading.",
    },
    StarterTask {
        group: "Get to know it",
        glyph: "dashboard-speed",
        title: "Look over CI",
        detail: "Finds the slow or flaky steps in your pipeline and explains each fix.",
        tag: "Write-up",
        prompt: "Review this repository's CI configuration. Find the slowest and flakiest steps and explain how to fix each one.",
    },
    StarterTask {
        group: "Ship a fix",
        glyph: "action-debug",
        title: "Find and fix a bug",
        detail: "Tracks down a real bug, fixes it and adds a test that proves it.",
        tag: "Pull request",
        prompt: "Look for a real bug in this repository. Explain what goes wrong, then fix it and add a test that covers it.",
    },
    StarterTask {
        group: "Ship a fix",
        glyph: "document",
        title: "Bring the README up to date",
        detail: "Checks setup and usage against the code and fixes what's stale.",
        tag: "Pull request",
        prompt: "Read the README and the code, then update the README so its setup and usage steps are accurate.",
    },
    StarterTask {
        group: "Ship a fix",
        glyph: "action-test",
        title: "Add missing tests",
        detail: "Covers an important part that has few tests today, using your setup.",
        tag: "Pull request",
        prompt: "Find an important part of this repository with little test coverage and add focused tests for it.",
    },
    StarterTask {
        group: "Ship a fix",
        glyph: "trash-bin-minimalistic",
        title: "Clear out unused code",
        detail: "Removes code and dependencies nothing uses, then runs your checks.",
        tag: "Pull request",
        prompt: "Find code and dependencies in this repository that nothing uses. Remove them, then run the checks to confirm nothing broke.",
    },
];

/// What a checkout buys, as the plan cards name it.
fn offer_name(offer: Option<&str>) -> Option<&'static str> {
    use zuse_protocol::cloud_billing::plans;
    match offer? {
        plans::CLOUD_TRIAL_OFFER => Some("Cloud · $1 for the first week"),
        id => plans::PlanId::for_offer(id, false).map(|plan| plan.plan().name),
    }
}

/// The Plan step's width: up to three plan cards per row.
const PLAN_WIDTH: f32 = 1120.;

/// The T3 Code threads on this computer.
#[derive(Clone, PartialEq)]
pub struct T3Threads {
    /// "8 threads in 1 project".
    pub summary: String,
    /// Nothing is left to bring over.
    pub imported: bool,
}

pub struct Onboarding {
    flow: Flow,
    desktop: bool,
    account: Account,
    team: Option<Entity<TeamCard>>,
    repositories: Option<Entity<RepositoryPanel>>,
    slack: Option<Entity<SlackPanel>>,
    local_agents: Option<Result<Vec<LocalAgent>, String>>,
    t3_threads: Option<T3Threads>,
    /// The project added from this computer, by name.
    folder: Option<String>,
    name: Entity<TextInput>,
    /// The name field has been filled in once, so later account changes
    /// never overwrite what was typed.
    name_seeded: bool,
    /// "Create my own workspace instead" was chosen over an invitation.
    create_own: bool,
    /// "Add N repositories" was pressed: move on once they are added.
    advance_after_adding: bool,
    slack_open: bool,
    discord_started: bool,
    linear_started: bool,
    pair_phone: bool,
    task: usize,
    repository: Option<String>,
    announced: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Event> for Onboarding {}
impl EventEmitter<StartChat> for Onboarding {}
impl EventEmitter<StartSetupChat> for Onboarding {}

impl Onboarding {
    /// `desktop`: this computer's agents and folders can be set up here.
    pub fn new(desktop: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| {
            TextInput::new("Workspace name", window, cx).with_single_line_metrics(15., 22.)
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
            t3_threads: None,
            folder: None,
            name,
            name_seeded: false,
            create_own: false,
            advance_after_adding: false,
            slack_open: false,
            discord_started: false,
            linear_started: false,
            pair_phone: false,
            task: 0,
            repository: None,
            announced: false,
            _subscriptions: subscriptions,
        }
    }

    pub fn facts(&self, cx: &App) -> Facts {
        let (has_workspace, can_invite, can_pay) = match &self.team {
            Some(team) => {
                let team = team.read(cx);
                // Without workspaces on this server nothing can be named, so
                // the required step never blocks.
                (
                    team.has_workspace() || !team.workspaces_available(),
                    team.can_invite(),
                    team.can_pay(),
                )
            }
            // Without the workspace card yet, nothing is known about the
            // role: the invite step waits rather than walking past.
            None => (true, None, None),
        };
        let (subscribed, repositories) = self
            .repositories
            .as_ref()
            .map(|p| {
                let p = p.read(cx);
                (p.plan_status(), p.cloud_setup().repositories)
            })
            .unwrap_or_default();
        let github = match self
            .repositories
            .as_ref()
            .map(|p| p.read(cx).github_identity().step)
        {
            None | Some(GithubLinkStep::Unavailable) => GithubIdentity::Unavailable,
            Some(GithubLinkStep::Loading) => GithubIdentity::Unknown,
            Some(GithubLinkStep::Link | GithubLinkStep::Waiting) => GithubIdentity::Unlinked,
            Some(GithubLinkStep::Linked) => GithubIdentity::Linked,
        };
        Facts {
            desktop: self.desktop,
            signed_in: self.account.signed_in,
            has_workspace,
            can_invite,
            can_pay,
            subscribed,
            repositories,
            github,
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
            // Signed out mid-flow: start again from sign-in.
            if self.account.signed_in && !account.signed_in && self.flow.path() != Path::Local {
                self.flow = Flow::default();
                self.name_seeded = false;
                self.create_own = false;
            }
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
            previous.update(cx, |p, cx| {
                p.set_onboarding_section(None, cx);
                p.set_onboarding_link(false, cx);
            });
        }
        if let Some(panel) = &panel {
            self._subscriptions
                .push(cx.observe(panel, |this, panel, cx| {
                    this.finish_adding(&panel, cx);
                    // The plan and the repositories decide the last steps.
                    this.sync(cx);
                }));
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
    pub fn set_t3_threads(&mut self, threads: Option<T3Threads>, cx: &mut Context<Self>) {
        if self.t3_threads != threads {
            self.t3_threads = threads;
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
        let link = !self.flow.finished() && self.flow.current() == Step::LinkGithub;
        if let Some(panel) = &self.repositories {
            panel.update(cx, |p, cx| {
                p.set_onboarding_section(section, cx);
                p.set_onboarding_link(link, cx);
            });
            if !self.flow.finished() && self.flow.current() == Step::BaseComputer {
                panel.update(cx, |p, cx| p.build_base_computer(cx));
            }
        }
        if self.flow.finished() && !self.announced {
            self.announced = true;
            cx.emit(Event::Finished {
                pair_phone: self.pair_phone,
            });
        }
        cx.notify();
    }

    /// After "Add N repositories", moves on once they are all added. A
    /// failed add stays on the step with the choice intact.
    fn finish_adding(&mut self, panel: &Entity<RepositoryPanel>, cx: &mut Context<Self>) {
        if !self.advance_after_adding || self.flow.current() != Step::Repositories {
            self.advance_after_adding = false;
            return;
        }
        let (busy, failed, added) = {
            let p = panel.read(cx);
            (
                p.repositories_busy(),
                p.repositories_failed(),
                p.cloud_setup().repositories,
            )
        };
        // The count can land a moment after the last add answers.
        if busy || (!failed && added == 0) {
            return;
        }
        self.advance_after_adding = false;
        if !failed {
            self.advance(cx);
        }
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
    /// "Keep using this computer": no plan, no cloud.
    pub(crate) fn keep_local(&mut self, cx: &mut Context<Self>) {
        if let Some(panel) = &self.repositories {
            panel.update(cx, |p, cx| p.cancel_plan_checkout(cx));
        }
        let facts = self.facts(cx);
        self.flow.keep_local(&facts);
        self.sync(cx);
    }
    /// A plan card's button: opens its checkout in the browser.
    fn check_out(&mut self, offer: &'static str, cx: &mut Context<Self>) {
        let Some(panel) = self.repositories.clone() else {
            return;
        };
        self.flow.checking_out();
        panel.update(cx, |p, cx| p.start_plan_checkout(offer, cx));
        self.sync(cx);
    }
    fn plan_checkout(&self, cx: &App) -> PlanCheckout {
        self.repositories
            .as_ref()
            .map(|p| p.read(cx).plan_checkout().clone())
            .unwrap_or_default()
    }
    /// Opens the setup chat on the base computer and finishes onboarding.
    /// The browser has no setup chats; it just finishes.
    pub(crate) fn open_setup_chat(&mut self, cx: &mut Context<Self>) {
        let start = self
            .repositories
            .as_ref()
            .filter(|_| self.desktop)
            .filter(|p| p.read(cx).base_computer().can_edit)
            .and_then(|p| p.read(cx).base_setup_chat());
        if let Some(start) = start {
            cx.emit(start);
        }
        self.flow.finish();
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
    /// Puts the Plan step's checkout in `state`, as if a plan card was
    /// pressed. For fixtures.
    #[doc(hidden)]
    pub fn fixture_checkout(&mut self, state: PlanCheckout, cx: &mut Context<Self>) {
        self.flow.checking_out();
        if let Some(panel) = &self.repositories {
            panel.update(cx, |p, cx| p.fixture_plan_checkout(state, cx));
        }
        self.sync(cx);
    }
    /// Opens Link your GitHub as a teammate who just joined, with linking
    /// already started there. For fixtures.
    #[doc(hidden)]
    pub fn fixture_link_github(&mut self, cx: &mut Context<Self>) {
        self.flow.joining();
        self.flow.linking_github();
        self.open_at(Some(Step::LinkGithub.slug()), cx);
    }
    /// Joins `invitation` as the Join button does. For fixtures.
    #[doc(hidden)]
    pub fn fixture_join(&mut self, invitation: &str, cx: &mut Context<Self>) {
        self.join(invitation, cx);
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
        // Without a plan, the first task is a chat on this computer.
        if self.flow.path() == Path::Local || self.flow.kept_local() {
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

    /// The primary action's label, whether it can run now and its glyph.
    pub(crate) fn primary(&self, cx: &App) -> (String, bool, Option<&'static str>) {
        let panel = self.repositories.as_ref().map(|p| p.read(cx));
        let setup = panel.map(|p| p.cloud_setup()).unwrap_or_default();
        match self.flow.current() {
            Step::SignIn if self.account.signing_in => {
                ("Waiting for your browser…".into(), false, None)
            }
            Step::SignIn => ("Continue with your browser".into(), true, None),
            Step::Workspace => {
                let busy = self.team.as_ref().is_some_and(|t| t.read(cx).busy());
                match self.invitations(cx).first() {
                    Some(invitation) if !self.create_own => {
                        (format!("Join {}", invitation.workspace), !busy, None)
                    }
                    _ => (
                        if busy {
                            "Creating…".into()
                        } else {
                            "Continue".into()
                        },
                        !busy && !self.name.read(cx).value(cx).trim().is_empty(),
                        None,
                    ),
                }
            }
            Step::Invite => {
                let Some(team) = self.team.as_ref().map(|t| t.read(cx)) else {
                    return ("Continue".into(), true, None);
                };
                let status = team.invite_status(cx);
                if team.can_invite().is_none() {
                    ("Setting up your workspace…".into(), false, None)
                } else if status.sending {
                    ("Sending…".into(), false, None)
                } else if status.finished && status.ready == 0 {
                    ("Continue".into(), true, None)
                } else if status.ready > 1 {
                    (
                        format!("Send {} invitations", status.ready),
                        status.can_send(),
                        None,
                    )
                } else if status.ready == 1 {
                    ("Send invitation".into(), status.can_send(), None)
                } else {
                    ("Add an email to invite".into(), false, None)
                }
            }
            Step::Repositories if self.flow.path() == Path::Local => {
                if self.folder.is_some() {
                    ("Continue".into(), true, None)
                } else {
                    ("Add a folder to continue".into(), false, None)
                }
            }
            Step::Repositories => {
                let Some(panel) = panel else {
                    return ("Continue".into(), self.folder.is_some(), None);
                };
                let chosen = panel.chosen_repositories();
                let busy = panel.repositories_busy();
                match panel.github_step() {
                    _ if self.folder.is_some() && setup.repositories == 0 && chosen == 0 => {
                        ("Continue".into(), true, None)
                    }
                    GithubStep::Connect => {
                        ("Continue with GitHub".into(), true, Some("site-github"))
                    }
                    GithubStep::Waiting => {
                        ("Waiting for GitHub…".into(), false, Some("site-github"))
                    }
                    GithubStep::Loading => ("Checking GitHub…".into(), false, None),
                    GithubStep::Unavailable => ("Continue".into(), true, None),
                    GithubStep::Connected if chosen > 0 => (
                        if busy {
                            "Adding…".into()
                        } else if chosen == 1 {
                            "Add 1 repository".into()
                        } else {
                            format!("Add {chosen} repositories")
                        },
                        !busy,
                        None,
                    ),
                    GithubStep::Connected if setup.repositories > 0 => {
                        ("Continue".into(), true, None)
                    }
                    GithubStep::Connected => ("Choose one to continue".into(), false, None),
                }
            }
            Step::CloudAgents => {
                if setup.agents {
                    ("Continue".into(), true, None)
                } else {
                    ("Connect one to continue".into(), false, None)
                }
            }
            Step::LinkGithub => match panel.map(|p| p.github_identity().step) {
                Some(GithubLinkStep::Link) => {
                    ("Continue with GitHub".into(), true, Some("site-github"))
                }
                Some(GithubLinkStep::Waiting) => ("Waiting for GitHub…".into(), false, None),
                Some(GithubLinkStep::Loading) => ("Checking GitHub…".into(), false, None),
                _ if self.link_reaches_nothing(cx) => {
                    if panel.is_some_and(|p| p.github_checking()) {
                        ("Checking…".into(), false, None)
                    } else {
                        ("Check again".into(), true, None)
                    }
                }
                _ => ("Continue".into(), true, None),
            },
            Step::Plan => match self.plan_checkout(cx) {
                PlanCheckout::Active => {
                    let facts = self.facts(cx);
                    if self.flow.steps(&facts).contains(&Step::BaseComputer) {
                        ("Set up your base computer".into(), true, None)
                    } else {
                        ("Continue".into(), true, None)
                    }
                }
                PlanCheckout::Waiting { url: Some(_), .. } => {
                    ("Reopen checkout".into(), true, Some("arrow-up-right"))
                }
                _ => ("Waiting for your plan…".into(), false, None),
            },
            Step::BaseComputer => {
                let base = panel.map(|p| p.base_computer());
                if self.desktop && base.is_some_and(|b| b.can_edit) {
                    ("Open the setup chat".into(), true, None)
                } else {
                    ("Continue".into(), true, None)
                }
            }
            Step::FirstTask => ("Start task".into(), true, None),
            Step::LocalAgents | Step::Anywhere => ("Continue".into(), true, None),
        }
    }
    #[cfg(test)]
    pub(crate) fn run_primary_for_tests(&mut self, cx: &mut Context<Self>) {
        match self.flow.current() {
            Step::BaseComputer => self.open_setup_chat(cx),
            Step::FirstTask => self.start_first_task(cx),
            _ => self.advance(cx),
        }
    }
    fn run_primary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.flow.current() {
            Step::SignIn => cx.emit(Event::SignIn),
            Step::Workspace => match self.invitations(cx).first() {
                Some(invitation) if !self.create_own => {
                    let id = invitation.id.clone();
                    self.join(&id, cx)
                }
                _ => self.create_workspace(cx),
            },
            Step::Repositories if self.flow.path() != Path::Local => {
                let Some(panel) = self.repositories.clone() else {
                    return self.advance(cx);
                };
                let (step, chosen, added) = {
                    let p = panel.read(cx);
                    (
                        p.github_step(),
                        p.chosen_repositories(),
                        p.cloud_setup().repositories,
                    )
                };
                match step {
                    GithubStep::Connect if !(self.folder.is_some() && added == 0) => {
                        panel.update(cx, |p, cx| p.connect_github(cx))
                    }
                    GithubStep::Connected if chosen > 0 => {
                        self.advance_after_adding = true;
                        panel.update(cx, |p, cx| p.add_chosen_repositories(window, cx));
                        self.finish_adding(&panel, cx);
                    }
                    _ => self.advance(cx),
                }
            }
            Step::LinkGithub => {
                let Some(panel) = self.repositories.clone() else {
                    return self.advance(cx);
                };
                if panel.read(cx).github_identity().step == GithubLinkStep::Link {
                    self.flow.linking_github();
                    panel.update(cx, |p, cx| p.link_github(cx));
                } else if self.link_reaches_nothing(cx) {
                    // "Check again": an admin may have granted access since.
                    panel.update(cx, |p, cx| p.refresh(cx));
                } else {
                    self.advance(cx);
                }
            }
            Step::Invite => {
                let Some(team) = self.team.clone() else {
                    return self.advance(cx);
                };
                let status = team.read(cx).invite_status(cx);
                if status.finished && status.ready == 0 {
                    self.advance(cx)
                } else {
                    team.update(cx, |team, cx| team.send_invitations(cx));
                }
            }
            Step::FirstTask => self.start_first_task(cx),
            Step::Plan => match self.plan_checkout(cx) {
                PlanCheckout::Active => self.advance(cx),
                PlanCheckout::Waiting { .. } => {
                    if let Some(panel) = &self.repositories {
                        panel.update(cx, |p, cx| p.reopen_plan_checkout(cx));
                    }
                }
                _ => {}
            },
            Step::BaseComputer => self.open_setup_chat(cx),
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

/// A row's trailing "Connect"-style button.
fn row_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    look::small_button(id, label)
}

impl Onboarding {
    fn sign_in_body(&self, cx: &mut Context<Self>) -> Div {
        column()
            .w_full()
            .gap(px(12.))
            .when_some(self.account.error.clone(), |v, e| v.child(look::error(e)))
            .child(self.primary_button(cx))
            .child(row().w_full().justify_center().child(look::note("or")))
            .child(
                look::secondary(
                    "onboarding-local",
                    "Use on this computer without an account",
                )
                .on_click(cx.listener(|this, _, _, cx| this.use_locally(cx))),
            )
            .when(self.account.signing_in, |v| {
                v.child(div().pt(px(4.)).child(look::note(
                    "Finish signing in in your browser. This page carries on by itself.",
                )))
            })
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
        let joining = self
            .team
            .as_ref()
            .and_then(|t| t.read(cx).joining().map(str::to_owned));
        let mut body = column().w_full().gap(px(12.));
        if !loaded {
            return body.child(
                row()
                    .gap(px(8.))
                    .child(look::spinner("onboarding-invitations", 14.))
                    .child(look::note("Checking for invitations…")),
            );
        }
        if !invitations.is_empty() && !self.create_own {
            let mut list = Vec::new();
            for (index, invitation) in invitations.iter().enumerate() {
                let id = invitation.id.clone();
                let join = row_button(
                    SharedString::from(format!("onboarding-join-{}", invitation.id)),
                    if joining.as_deref() == Some(invitation.id.as_str()) {
                        "Joining…"
                    } else {
                        "Join"
                    },
                )
                .when(!busy, |b| {
                    b.on_click(cx.listener(move |this, _, _, cx| this.join(&id, cx)))
                });
                list.push(
                    look::list_row(
                        index == 0,
                        Some(
                            crate::workspace_team::avatar(
                                &invitation.id,
                                &invitation.workspace,
                                32.,
                            )
                            .into_any_element(),
                        ),
                        invitation.workspace.clone(),
                        match &invitation.expires {
                            // A lone invitation has room to say when it lapses.
                            Some(expires) if invitations.len() == 1 => format!(
                                "{} invited you as {} · {expires}",
                                invitation.inviter, invitation.role
                            ),
                            _ => format!("Invited by {}", invitation.inviter),
                        },
                        (invitations.len() > 1).then(|| join.into_any_element()),
                    )
                    .into_any_element(),
                );
            }
            body = body
                .child(look::card(list))
                .child(self.primary_button(cx))
                .child(
                    look::link("onboarding-create-own", "Create my own workspace instead")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.create_own = true;
                            cx.notify();
                        })),
                );
        } else {
            body = body
                .child(look::field().child(div().flex_1().min_w_0().child(self.name.clone())))
                .child(self.primary_button(cx));
            if !invitations.is_empty() {
                body = body.child(
                    look::link("onboarding-back-to-invites", "Join an invitation instead")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.create_own = false;
                            cx.notify();
                        })),
                );
            }
        }
        body.when_some(failure, |v, e| v.child(look::error(e)))
    }

    /// "Invite your team": addresses as chips, then who was invited.
    fn invite_body(&self, cx: &mut Context<Self>) -> Div {
        let Some(team) = self.team.clone() else {
            return column();
        };
        let (ready, status, error) = {
            let card = team.read(cx);
            (
                card.can_invite().is_some(),
                card.invite_status(cx),
                card.error().map(str::to_owned),
            )
        };
        let mut body = column().w_full().gap(px(12.));
        if !ready {
            return body.child(
                row()
                    .gap(px(8.))
                    .child(look::spinner("onboarding-invite-wait", 14.))
                    .child(look::note("Setting up your workspace…")),
            );
        }
        if status.finished || status.sending {
            body = body.children(TeamCard::invite_results(&team, cx));
            if status.finished {
                body = body.child(
                    look::link("onboarding-invite-more", "Invite more people").on_click(
                        cx.listener(move |_, _, _, cx| {
                            team.update(cx, |team, cx| team.invite_more(cx))
                        }),
                    ),
                );
            }
        } else {
            let hint = team.read(cx).invite_hint(cx);
            body = body
                .children(TeamCard::invite_results(&team, cx))
                .child(TeamCard::invite_composer(&team, cx))
                .child(hint);
        }
        body.when_some(error, |v, e| v.child(look::error(e)))
    }

    fn local_agents_body(&self, cx: &mut Context<Self>) -> Div {
        let mut body = column().w_full().gap(px(12.));
        let mut list = Vec::new();
        let mut note = None;
        match &self.local_agents {
            None => {
                body = body.child(
                    row()
                        .gap(px(8.))
                        .child(look::spinner("onboarding-local-agents", 14.))
                        .child(look::note("Looking for agents on this computer…")),
                )
            }
            Some(Err(e)) => body = body.child(look::error(e.clone())),
            Some(Ok(agents)) => {
                let installed: Vec<&LocalAgent> = agents.iter().filter(|a| a.installed).collect();
                if installed.is_empty() {
                    body = body.child(look::note(
                        "No agent CLIs found yet. Install Claude Code, Codex or another agent, then turn it on in Settings → Agents.",
                    ));
                } else {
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
                                .child(look::list_row(
                                    index == 0,
                                    Some(
                                        look::tile(
                                            icon(crate::shell::provider_icon(&id)).size(px(16.)),
                                        )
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
                }
                let missing = agents.iter().filter(|a| !a.installed).count();
                if missing > 0 {
                    note = Some(look::note(format!(
                        "{missing} more can be installed later from Settings → Agents."
                    )));
                }
            }
        }
        list.extend(self.t3_row(list.is_empty(), cx));
        if !list.is_empty() {
            body = body.child(look::card(list));
        }
        body.children(note)
    }

    fn folder_row(&self, first: bool, cx: &mut Context<Self>) -> AnyElement {
        let trailing = match &self.folder {
            Some(name) => look::connected(format!("{name} added")).into_any_element(),
            None => row_button("onboarding-add-folder", "Choose folder")
                .on_click(cx.listener(|_, _, _, cx| cx.emit(Event::AddFolder)))
                .into_any_element(),
        };
        look::list_row(
            first,
            Some(look::glyph_tile("folder").into_any_element()),
            "A folder on this computer",
            "Agents work on it here, with your local tools",
            Some(trailing),
        )
        .into_any_element()
    }

    /// The list's last row, only where T3 Code has threads. Importing is done
    /// once, so it is a button and then a check, not a switch.
    fn t3_row(&self, first: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t3 = self.t3_threads.clone()?;
        let trailing = if t3.imported {
            look::connected("Imported").into_any_element()
        } else {
            row_button("onboarding-import-t3", "Import")
                .on_click(cx.listener(|_, _, _, cx| cx.emit(Event::ImportT3)))
                .into_any_element()
        };
        Some(
            look::list_row(
                first,
                Some(look::glyph_tile("history").into_any_element()),
                "T3 Code",
                t3.summary,
                Some(trailing),
            )
            .into_any_element(),
        )
    }

    fn repositories_body(&self, cx: &mut Context<Self>) -> Div {
        let mut body = column().w_full().gap(px(12.));
        if self.flow.path() != Path::Local
            && let Some(panel) = &self.repositories
        {
            body = body.child(panel.clone());
        }
        if self.desktop && !self.github_card_leads(cx) {
            body = body.child(look::card(vec![self.folder_row(true, cx)]));
        }
        body
    }

    /// The GitHub connection's card has the step's next action, so the
    /// step's own button and the folder row step aside.
    fn github_card_leads(&self, cx: &App) -> bool {
        matches!(self.flow.current(), Step::Repositories | Step::LinkGithub)
            && self
                .repositories
                .as_ref()
                .is_some_and(|p| p.read(cx).github_needs_input())
    }

    /// The Cloud panel, drawing this step's section in onboarding's look.
    fn panel_body(&self) -> Div {
        let mut body = column().w_full();
        if let Some(panel) = &self.repositories {
            body = body.child(panel.clone());
        }
        body
    }

    fn anywhere_body(&self, cx: &mut Context<Self>) -> Div {
        let mut list = Vec::new();
        if self.slack.is_some() {
            list.push(
                look::list_row(
                    true,
                    Some(look::tile(img("icons/slack-mark.svg").size(px(16.))).into_any_element()),
                    "Slack",
                    "Start cloud tasks from a channel",
                    Some(
                        row_button(
                            "onboarding-slack",
                            if self.slack_open { "Hide" } else { "Connect" },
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
        let discord = if self.discord_started {
            look::note("Finish in your browser").into_any_element()
        } else {
            row_button("onboarding-discord", "Connect")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.discord_started = true;
                    cx.emit(Event::ConnectDiscord);
                    cx.notify();
                }))
                .into_any_element()
        };
        list.push(
            look::list_row(
                list.is_empty(),
                Some(look::tile(img("icons/discord-mark.svg").size(px(16.))).into_any_element()),
                "Discord",
                "Install the Discord app in your server",
                Some(discord),
            )
            .into_any_element(),
        );
        let linear = if self.linear_started {
            look::note("Finish in your browser").into_any_element()
        } else {
            row_button("onboarding-linear", "Connect")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.linear_started = true;
                    cx.emit(Event::ConnectLinear);
                    cx.notify();
                }))
                .into_any_element()
        };
        list.push(
            look::list_row(
                list.is_empty(),
                Some(
                    look::tile(img("plugin-icons/linear.app").size(px(18.)).rounded(px(4.)))
                        .into_any_element(),
                ),
                "Linear",
                "Hand issues to agents",
                Some(linear),
            )
            .into_any_element(),
        );
        if !self.desktop {
            list.push(
                look::list_row(
                    false,
                    Some(look::glyph_tile("laptop").into_any_element()),
                    "Desktop app",
                    "Run agents on your own computer",
                    Some(
                        row_button("onboarding-desktop", "Download")
                            .on_click(|_, _, cx| cx.open_url(zuse_protocol::presentation::WEBSITE))
                            .into_any_element(),
                    ),
                )
                .into_any_element(),
            );
        }
        list.push(
            look::list_row(
                false,
                Some(look::glyph_tile("smartphone").into_any_element()),
                "Phone",
                "Follow and answer agents from the Zuse app",
                Some(if self.pair_phone {
                    div()
                        .id("onboarding-phone")
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.pair_phone = false;
                            cx.notify();
                        }))
                        .child(look::connected("After setup"))
                        .into_any_element()
                } else {
                    row_button("onboarding-phone", "Pair")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.pair_phone = true;
                            cx.notify();
                        }))
                        .into_any_element()
                }),
            )
            .into_any_element(),
        );
        column()
            .w_full()
            .gap(px(12.))
            .child(look::card(list))
            .when(self.pair_phone, |v| {
                v.child(look::note(
                    "Remote access opens when you finish, with a code to scan.",
                ))
            })
            .when_some(
                self.slack.clone().filter(|_| self.slack_open),
                |v, slack| v.child(slack),
            )
    }

    /// The Plan step: the plan cards, or the wait for checkout, or the plan
    /// that arrived; always the way to keep Zuse on this computer instead.
    fn plan_body(&self, cx: &mut Context<Self>) -> Div {
        use crate::cloud_billing_view::{Action, Data, plans};
        let mut body = column().w_full().gap(px(16.));
        let Some(panel) = self.repositories.clone() else {
            return body;
        };
        let (subscribed, catalog, checkout) = {
            let p = panel.read(cx);
            (
                p.plan_status(),
                p.plan_catalog().cloned(),
                p.plan_checkout().clone(),
            )
        };
        match &checkout {
            PlanCheckout::Active => {
                return body.child(look::card(vec![
                    look::list_row(
                        true,
                        Some(look::glyph_tile("cloud").into_any_element()),
                        "Cloud is active",
                        "Ready for this workspace's cloud chats",
                        Some(look::connected("Paid").into_any_element()),
                    )
                    .into_any_element(),
                    look::list_row(
                        false,
                        Some(look::glyph_tile("calendar").into_any_element()),
                        "1-on-1 setup call",
                        "Included with your subscription. We'll help set up your repositories, agents, and team.",
                        Some(
                            look::small_button("onboarding-book-setup-call", "Book a call")
                                .on_click(|_, _, cx| {
                                    cx.open_url(zuse_protocol::cloud_billing::plans::SETUP_CALL_URL);
                                })
                                .into_any_element(),
                        ),
                    )
                    .into_any_element(),
                ]));
            }
            PlanCheckout::Waiting { url, .. } => {
                let slow = checkout.slow();
                let card = look::card(vec![
                    look::list_row(
                        true,
                        Some(
                            look::tile(look::spinner("onboarding-plan-wait", 16.))
                                .into_any_element(),
                        ),
                        if slow {
                            "Still waiting for your payment"
                        } else {
                            "Waiting for checkout"
                        },
                        offer_name(checkout.offer()).unwrap_or("Cloud"),
                        None,
                    )
                    .into_any_element(),
                ]);
                body = body.child(card).child(look::note(match (slow, url.is_some()) {
                    (true, _) => "If you closed the checkout tab, reopen it, or choose another plan.",
                    (false, true) => {
                        "Pay in the browser tab that opened. This page moves on by itself once your plan is active."
                    }
                    (false, false) => "Starting your plan. This page moves on by itself.",
                }));
                return body;
            }
            _ => {}
        }
        if subscribed.is_none() || catalog.is_none() && subscribed != Some(false) {
            return body.child(
                row()
                    .gap(px(8.))
                    .child(look::spinner("onboarding-plan-loading", 14.))
                    .child(look::note("Checking your workspace's plan…")),
            );
        }
        if let Some(error) = checkout.error() {
            let offer = checkout.offer();
            body = body.child(
                row()
                    .id("onboarding-plan-error")
                    .role(Role::Alert)
                    .w_full()
                    .gap(px(12.))
                    .px(px(14.))
                    .py(px(10.))
                    .rounded(px(look::CARD_RADIUS))
                    .border_1()
                    .border_color(s::destructive_text().opacity(0.3))
                    .bg(s::destructive_text().opacity(0.06))
                    .child(
                        icon("danger-triangle")
                            .size(px(16.))
                            .text_color(s::destructive_text()),
                    )
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(look::text())
                                    .child("Checkout couldn't start"),
                            )
                            .child(look::note(error.to_owned())),
                    )
                    .when_some(offer, |v, offer| {
                        v.child(
                            look::small_button("onboarding-plan-retry", "Try again").on_click(
                                cx.listener(move |this, _, _, cx| this.check_out(offer, cx)),
                            ),
                        )
                    }),
            );
        }
        let data = Data::plans(
            subscribed,
            catalog.as_ref(),
            matches!(checkout, PlanCheckout::Opening { .. }),
        );
        body.child(plans::plans_row(
            &data,
            cx,
            |this: &mut Self, action, _, cx| {
                if let Action::Checkout(offer) = action {
                    this.check_out(offer, cx)
                }
            },
        ))
    }

    /// "This is your base computer": the build with every connected
    /// repository, and what the setup chat does next.
    fn base_computer_body(&self, cx: &mut Context<Self>) -> Div {
        use crate::cloud_settings::kit::{self, Tone};
        let Some(panel) = self.repositories.clone() else {
            return column();
        };
        let base = panel.read(cx).base_computer();
        let count = base.repositories.len();
        let carries = match count {
            1 => "1 repository".to_owned(),
            n => format!("{n} repositories"),
        };
        let (status, pill, meter): (String, Div, Option<f32>) = match &base.build {
            BaseBuild::Loading => (
                "Getting ready…".into(),
                kit::pill("Starting", Tone::Progress),
                Some(0.02),
            ),
            BaseBuild::Starting | BaseBuild::Queued => (
                format!("Waiting for a build machine · {carries}"),
                kit::pill("Queued", Tone::Progress),
                Some(0.04),
            ),
            BaseBuild::Building { phase, fraction } => (
                format!("{phase} · {carries}"),
                kit::pill("Building", Tone::Progress),
                Some(*fraction),
            ),
            BaseBuild::Ready => (
                format!("Built with {carries}"),
                kit::pill("Ready", Tone::Ready),
                None,
            ),
            BaseBuild::Failed(reason) => {
                ((*reason).to_owned(), kit::pill("Failed", Tone::Error), None)
            }
        };
        let failed = matches!(base.build, BaseBuild::Failed(_));
        let mut chips = row().flex_wrap().gap(px(6.));
        for name in base.repositories.iter().take(4) {
            chips = chips.child(
                row()
                    .h(px(24.))
                    .px(px(8.))
                    .gap(px(5.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(look::hairline())
                    .bg(s::frame_bg())
                    .child(icon("site-github").size(px(12.)).text_color(look::muted()))
                    .child(
                        div()
                            .font_family("Geist Mono")
                            .text_size(px(11.))
                            .text_color(look::text())
                            .child(name.clone()),
                    ),
            );
        }
        if count > 4 {
            chips = chips.child(look::note(format!("and {} more", count - 4)));
        }
        let computer = column()
            .w_full()
            .child(look::list_row(
                true,
                Some(look::glyph_tile("monitor").into_any_element()),
                "Base computer",
                status,
                Some(
                    row()
                        .gap(px(8.))
                        .child(pill)
                        .when(failed && base.can_edit, |v| {
                            v.child(
                                look::small_button("onboarding-base-retry", "Try again").on_click(
                                    cx.listener(|this, _, _, cx| {
                                        if let Some(panel) = &this.repositories {
                                            panel.update(cx, |p, cx| p.retry_base_computer(cx));
                                        }
                                    }),
                                ),
                            )
                        })
                        .into_any_element(),
                ),
            ))
            .when_some(meter, |v, fraction| {
                v.child(
                    div()
                        .px(px(14.))
                        .pb(px(12.))
                        .child(kit::meter(fraction, 6.)),
                )
            })
            .when(count > 0, |v| {
                v.child(
                    div()
                        .px(px(14.))
                        .py(px(12.))
                        .border_t_1()
                        .border_color(look::hairline())
                        .child(chips),
                )
            });
        let chat = self.desktop && base.can_edit;
        let steps: [(&str, String); 3] = [
            (
                "Built with your repositories",
                format!(
                    "Your {carries} are copied in, so every chat starts with the code already there."
                ),
            ),
            (
                "The setup agent checks what they need",
                "It reads your code, works out the tools it uses, like Rust or Node, and tests a setup script that installs them.".into(),
            ),
            (
                "You review and apply",
                if chat {
                    "It tells you what it will install and why. Nothing changes until you press Rebuild in the chat.".into()
                } else {
                    "Its proposal waits for an owner or admin to review and rebuild.".into()
                },
            ),
        ];
        let mut explain = column().w_full().gap(px(14.));
        for (index, (title, detail)) in steps.into_iter().enumerate() {
            explain = explain.child(
                row()
                    .items_start()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_none()
                            .size(px(22.))
                            .rounded_full()
                            .border_1()
                            .border_color(look::hairline())
                            .bg(look::surface())
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(11.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(look::text())
                            .child(format!("{}", index + 1)),
                    )
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .line_height(px(20.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(look::text())
                                    .child(title),
                            )
                            .child(look::note(detail)),
                    ),
            );
        }
        column()
            .w_full()
            .gap(px(20.))
            .child(look::card(vec![computer.into_any_element()]))
            .child(explain)
            .when(!self.desktop, |v| {
                v.child(look::note(
                    "The setup chat runs from the Zuse desktop app, or from Settings → Machine there.",
                ))
            })
    }

    fn heading(&self, cx: &App) -> (String, SharedString) {
        if self.flow.current() == Step::LinkGithub {
            return self.link_github_heading(cx);
        }
        let (title, summary) = self.step_heading(cx);
        (title, summary.into())
    }
    /// "Link your GitHub" in the workspace's name; once linked, who cloud
    /// chats push as, or whom to ask when that reaches none of the
    /// workspace's repositories.
    fn link_github_heading(&self, cx: &App) -> (String, SharedString) {
        let link = self
            .repositories
            .as_ref()
            .map(|p| p.read(cx).github_identity());
        if let Some(link) = link.as_ref().filter(|l| l.step == GithubLinkStep::Linked) {
            let summary = if self.link_reaches_nothing(cx) {
                match link.organizations_label() {
                    Some(org) => format!(
                        "You don't have access to {org}'s repositories on GitHub yet. Ask an org admin, then check again."
                    ),
                    None => "You don't have access to the workspace's repositories on GitHub yet. Ask an org admin, then check again.".into(),
                }
            } else {
                match &link.login {
                    Some(login) => {
                        format!("Cloud chats push and open pull requests as @{login}.")
                    }
                    None => "Cloud chats push and open pull requests as you.".into(),
                }
            };
            return ("You're linked".into(), summary.into());
        }
        let workspace = self
            .team
            .as_ref()
            .and_then(|t| t.read(cx).selected_workspace_name())
            .filter(|name| !name.trim().is_empty());
        let summary = match workspace {
            Some(name) => format!("Cloud chats in {name} push and open pull requests as you."),
            None => "Cloud chats push and open pull requests as you.".into(),
        };
        ("Link your GitHub".into(), summary.into())
    }
    /// Linked, but this GitHub account reaches none of the workspace's
    /// repositories: the step asks to check again.
    fn link_reaches_nothing(&self, cx: &App) -> bool {
        self.repositories.as_ref().is_some_and(|p| {
            let link = p.read(cx).github_identity();
            link.step == GithubLinkStep::Linked && link.reachable == 0
        })
    }
    /// The primary button waits on GitHub in the browser.
    fn primary_waiting(&self, cx: &App) -> bool {
        let Some(panel) = self.repositories.as_ref().map(|p| p.read(cx)) else {
            return false;
        };
        match self.flow.current() {
            Step::LinkGithub => panel.github_identity().step == GithubLinkStep::Waiting,
            Step::Repositories => panel.github_step() == GithubStep::Waiting,
            _ => false,
        }
    }
    /// Under the waiting button: "Finish in your browser · Reopen · Cancel".
    fn link_github_waiting(&self, cx: &mut Context<Self>) -> Option<Div> {
        let panel = self.repositories.clone()?;
        let (waiting, url) = {
            let p = panel.read(cx);
            (p.github_waiting_in_browser(), p.github_sign_in_url())
        };
        if !(self.primary_waiting(cx) && waiting) {
            return None;
        }
        let dot = || {
            div()
                .text_size(px(13.))
                .text_color(look::muted())
                .child("·")
        };
        let cancel = panel.clone();
        Some(
            row()
                .w_full()
                .justify_center()
                .gap(px(8.))
                .child(look::note("Finish in your browser"))
                .when_some(url, |v, url| {
                    v.child(dot()).child(
                        look::link("onboarding-link-github-reopen", "Reopen")
                            .text_size(px(13.))
                            .text_color(look::text())
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                    )
                })
                .child(dot())
                .child(
                    look::link("onboarding-link-github-cancel", "Cancel")
                        .text_size(px(13.))
                        .text_color(look::text())
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cancel.update(cx, |p, cx| p.cancel_github_sign_in(cx))
                        })),
                ),
        )
    }
    fn step_heading(&self, cx: &App) -> (String, &'static str) {
        let github = self
            .repositories
            .as_ref()
            .map(|p| p.read(cx).github_step())
            .unwrap_or(GithubStep::Connected);
        match self.flow.current() {
            Step::SignIn => (
                "Sign in to Zuse".into(),
                "Your workspace, repositories and agents follow you to every computer.",
            ),
            Step::Workspace => match self.invitations(cx).first() {
                Some(invitation) if !self.create_own => (
                    format!("Join {}", invitation.workspace),
                    "You were invited. Join to work with your team's repositories and agents.",
                ),
                _ => (
                    "Name your workspace".into(),
                    "Your team, repositories and agents live here. You can rename it any time.",
                ),
            },
            Step::Invite => {
                let status = self
                    .team
                    .as_ref()
                    .map(|t| t.read(cx).invite_status(cx))
                    .filter(|status| status.finished);
                if let Some(status) = status {
                    (
                        status.outcome_heading().into(),
                        if status.sent > 0 {
                            "They'll get an email with a link to join. You can invite more any time from Settings → Workspace."
                        } else {
                            "Nobody new was invited. Each address below says why."
                        },
                    )
                } else {
                    (
                        "Invite your team".into(),
                        "Teammates share this workspace's repositories, agents and billing. Their chats stay private until they share them.",
                    )
                }
            }
            Step::LocalAgents => (
                "Agents on this computer".into(),
                "Turn on the agents you want to use. Their logins stay on this computer.",
            ),
            Step::Repositories if self.flow.path() == Path::Local => (
                "Add a project".into(),
                "Pick a folder on this computer for agents to work in.",
            ),
            Step::Repositories if github != GithubStep::Connected => (
                "Connect GitHub".into(),
                "Agents work in their own cloud computer and only see the repositories you pick.",
            ),
            Step::Repositories => (
                "Choose repositories".into(),
                "Agents can work on these. Add more any time in Settings.",
            ),
            // Drawn by `link_github_heading`.
            Step::LinkGithub => ("Link your GitHub".into(), ""),
            Step::CloudAgents => (
                "Bring your AI subscriptions".into(),
                "Run cloud agents on the plans you already pay for. Logins on this computer aren't touched.",
            ),
            Step::Anywhere => (
                "Work from anywhere".into(),
                "Agents get more done when they're where you already work.",
            ),
            Step::Plan => match self.plan_checkout(cx) {
                PlanCheckout::Active => (
                    "Cloud is ready".into(),
                    "Your plan is active. Next, the computer every cloud chat starts from.",
                ),
                PlanCheckout::Waiting { .. } => (
                    "Finish checkout in your browser".into(),
                    "Your plan starts as soon as the payment goes through.",
                ),
                _ => (
                    "Choose a plan for Cloud".into(),
                    "Cloud agents work on their own computers, even when this one is asleep. Zuse on this computer stays free.",
                ),
            },
            Step::BaseComputer => (
                "This is your base computer".into(),
                "Every cloud chat starts from it. We're building it now with the repositories you connected.",
            ),
            Step::FirstTask => (
                "Give your agent its first job".into(),
                "It opens as a new chat you can edit before sending.",
            ),
        }
    }

    fn primary_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let (label, enabled, glyph) = self.primary(cx);
        if self.primary_waiting(cx) {
            return look::waiting("onboarding-primary", label);
        }
        look::primary("onboarding-primary", label, enabled, glyph).when(enabled, |b| {
            b.on_click(cx.listener(|this, _, window, cx| this.run_primary(window, cx)))
        })
    }

    /// Back on the left and Skip on the right, as quiet text.
    fn back_and_skip(&self, cx: &mut Context<Self>) -> Option<Div> {
        let facts = self.facts(cx);
        let step = self.flow.current();
        // Choosing a plan, Back sits above the title instead.
        let back = self.flow.can_go_back(&facts) && !self.choosing_plan(cx);
        // Sign-in's skip is the "without an account" button; the plan's
        // keeps Zuse on this computer.
        let linked = step == Step::LinkGithub
            && self
                .repositories
                .as_ref()
                .is_some_and(|p| p.read(cx).github_identity().step == GithubLinkStep::Linked);
        // Once linked there's nothing to skip; reaching none of the
        // repositories, "Continue anyway" goes on without them.
        let anyway = linked && self.link_reaches_nothing(cx);
        let skip = step.skippable()
            && step != Step::SignIn
            && (step != Step::Plan || self.choosing_plan(cx))
            && !linked;
        (back || skip || anyway).then(|| {
            row()
                .w_full()
                .justify_between()
                .child(if back {
                    look::link("onboarding-back", "Back")
                        .child(icon("arrow-left").size(px(14.)).text_color(look::muted()))
                        .flex_row_reverse()
                        .on_click(cx.listener(|this, _, _, cx| this.back(cx)))
                        .into_any_element()
                } else {
                    div().into_any_element()
                })
                .when(anyway, |v| {
                    v.child(
                        look::link("onboarding-continue-anyway", "Continue anyway")
                            .on_click(cx.listener(|this, _, _, cx| this.advance(cx))),
                    )
                })
                .when(skip, |v| {
                    v.child(
                        look::link(
                            "onboarding-skip",
                            match step {
                                Step::BaseComputer => "Skip the setup chat",
                                Step::Plan if self.desktop => "Keep using this computer",
                                Step::Plan => "Not now",
                                _ => "Skip",
                            },
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if step == Step::Plan {
                                this.keep_local(cx)
                            } else {
                                this.skip(cx)
                            }
                        })),
                    )
                })
        })
    }

    /// Logo and wordmark on the left; Sign out on the right when signed in.
    fn top_bar(&self, cx: &mut Context<Self>) -> Div {
        row()
            .w_full()
            .h(px(72.))
            .flex_none()
            .px(px(32.))
            .justify_between()
            .child(
                row()
                    .gap(px(8.))
                    .child(icon("zuse-logo").size(px(22.)).text_color(look::text()))
                    .child(
                        div()
                            .text_size(px(17.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(look::text())
                            .child("Zuse"),
                    ),
            )
            .when(self.account.signed_in, |v| {
                v.child(
                    look::link("onboarding-sign-out", "Sign out")
                        .text_size(px(13.))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(Event::SignOut))),
                )
            })
    }

    /// The step's form: title, why, content, the primary action, then Back
    /// and Skip.
    fn form(&self, cx: &mut Context<Self>) -> Div {
        let (heading, summary) = self.heading(cx);
        let step = self.flow.current();
        // Sign-in and the workspace step place the primary button inside
        // their content, beside the field it submits.
        let inline_primary = matches!(step, Step::SignIn | Step::Workspace)
            || self.github_card_leads(cx)
            || (step == Step::Plan
                && !matches!(
                    self.plan_checkout(cx),
                    PlanCheckout::Active | PlanCheckout::Waiting { url: Some(_), .. }
                ));
        let body = match step {
            Step::SignIn => self.sign_in_body(cx),
            Step::Workspace => self.workspace_body(cx),
            Step::Invite => self.invite_body(cx),
            Step::LocalAgents => self.local_agents_body(cx),
            Step::Repositories => self.repositories_body(cx),
            Step::CloudAgents | Step::LinkGithub => self.panel_body(),
            Step::Anywhere => self.anywhere_body(cx),
            Step::Plan => self.plan_body(cx),
            Step::BaseComputer => self.base_computer_body(cx),
            Step::FirstTask => column(),
        };
        // A sign-in dialog takes the step's place: no title or buttons
        // behind it, and nothing over the art panel.
        if step == Step::CloudAgents
            && self
                .repositories
                .as_ref()
                .is_some_and(|panel| panel.read(cx).agent_dialog_open())
        {
            return column().w_full().max_w(px(look::FORM_WIDTH)).child(body);
        }
        // Right after joining or creating, the next steps say where you are.
        let arrived = self
            .team
            .as_ref()
            .and_then(|t| t.read(cx).welcome())
            .filter(|(_, joined)| match step {
                Step::Workspace | Step::SignIn => false,
                Step::Invite => !joined,
                _ => *joined && self.flow.path() == Path::Joined,
            })
            .map(|(name, joined)| {
                if joined {
                    format!("You joined {name}")
                } else {
                    format!("{name} is ready")
                }
            });
        // Plans sit side by side, so choosing one takes the whole page.
        let wide = self.choosing_plan(cx);
        column()
            .w_full()
            .max_w(px(if wide { PLAN_WIDTH } else { look::FORM_WIDTH }))
            .when_some(arrived, |v, arrived| {
                v.child(div().pb(px(14.)).child(look::connected(arrived)))
            })
            .when(wide && self.flow.can_go_back(&self.facts(cx)), |v| {
                v.child(
                    row().pb(px(16.)).child(
                        look::link("onboarding-back-top", "Back")
                            .child(icon("arrow-left").size(px(14.)).text_color(look::muted()))
                            .flex_row_reverse()
                            .on_click(cx.listener(|this, _, _, cx| this.back(cx))),
                    ),
                )
            })
            .child(look::title(heading))
            .child(div().pt(px(6.)).child(look::subtitle(summary)))
            .child(div().pt(px(24.)).child(body))
            .when(!inline_primary, |v| {
                v.child(div().pt(px(16.)).child(self.primary_button(cx)))
            })
            .when_some(self.link_github_waiting(cx), |v, line| {
                v.child(div().pt(px(12.)).child(line))
            })
            .when(
                step == Step::Plan
                    && matches!(self.plan_checkout(cx), PlanCheckout::Waiting { .. }),
                |v| {
                    v.child(
                        row()
                            .pt(px(20.))
                            .w_full()
                            .justify_between()
                            .child(
                                look::link("onboarding-plan-cancel", "Choose another plan")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(panel) = &this.repositories {
                                            panel.update(cx, |p, cx| p.cancel_plan_checkout(cx));
                                        }
                                    })),
                            )
                            .child(
                                look::link(
                                    "onboarding-plan-keep-local",
                                    "Keep using this computer",
                                )
                                .on_click(cx.listener(|this, _, _, cx| this.keep_local(cx))),
                            ),
                    )
                },
            )
            .when_some(
                self.back_and_skip(cx)
                    // Waiting has its own row; while checkout opens, keeping this
                    // computer stays available.
                    .filter(|_| {
                        !(step == Step::Plan
                            && matches!(self.plan_checkout(cx), PlanCheckout::Waiting { .. }))
                    }),
                |v, row| v.child(div().pt(px(20.)).child(row)),
            )
    }

    /// The plan cards are up: the page drops its picture for them.
    fn choosing_plan(&self, cx: &App) -> bool {
        self.flow.current() == Step::Plan
            && !matches!(
                self.plan_checkout(cx),
                PlanCheckout::Active | PlanCheckout::Waiting { .. }
            )
    }

    /// The first task: grouped cards in a dialog over the app.
    fn first_task_dialog(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let repositories = self.first_task_repositories(cx);
        let chosen = self
            .repository
            .clone()
            .filter(|id| repositories.iter().any(|r| &r.project_id == id))
            .or_else(|| repositories.first().map(|r| r.project_id.clone()));
        let chosen_name = repositories
            .iter()
            .find(|r| Some(&r.project_id) == chosen.as_ref())
            .map(|r| r.display_name.clone());
        let subtitle = match &chosen_name {
            Some(name) => row()
                .flex_wrap()
                .gap(px(4.))
                .child(look::note("It works on"))
                .child(
                    row()
                        .gap(px(4.))
                        .child(icon("site-github").size(px(13.)).text_color(look::text()))
                        .child(
                            div()
                                .font_family("Geist Mono")
                                .text_size(px(12.))
                                .text_color(look::text())
                                .child(name.clone()),
                        ),
                )
                .child(look::note(
                    "in a cloud computer while you look around, then reports back.",
                )),
            None => row().child(look::note(
                "It opens as a new chat you can edit before sending.",
            )),
        };
        let mut card = look::dialog_card(640.)
            .id("onboarding-first-task")
            .role(Role::Dialog)
            .aria_label("Give your agent its first job")
            .max_h(px(
                (f32::from(window.viewport_size().height) - 48.).max(320.)
            ))
            .overflow_y_scroll()
            .p(px(20.))
            .child(
                row()
                    .items_start()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .text_size(px(20.))
                            .line_height(px(26.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(look::text())
                            .child("Give your agent its first job"),
                    )
                    .child(
                        look::close_button("onboarding-first-task-close")
                            .on_click(cx.listener(|this, _, _, cx| this.skip(cx))),
                    ),
            )
            .child(div().pt(px(4.)).child(subtitle));
        if repositories.len() > 1 {
            let mut chips = row().flex_wrap().gap(px(6.)).pt(px(12.));
            for repository in repositories.iter().take(6) {
                let selected = chosen.as_deref() == Some(repository.project_id.as_str());
                let id = repository.project_id.clone();
                chips = chips.child(
                    div()
                        .id(SharedString::from(format!(
                            "onboarding-repo-{}",
                            repository.project_id
                        )))
                        .role(Role::RadioButton)
                        .aria_label(SharedString::from(repository.display_name.clone()))
                        .aria_selected(selected)
                        .tab_index(0)
                        .h(px(26.))
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .rounded(px(13.))
                        .border_1()
                        .border_color(if selected {
                            look::ink()
                        } else {
                            look::hairline()
                        })
                        .cursor_pointer()
                        .text_size(px(12.))
                        .text_color(if selected {
                            look::text()
                        } else {
                            look::muted()
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.repository = Some(id.clone());
                            cx.notify();
                        }))
                        .child(repository.display_name.clone()),
                );
            }
            card = card.child(chips);
        }
        let mut groups: Vec<(&'static str, Vec<usize>)> = Vec::new();
        for (index, task) in STARTER_TASKS.iter().enumerate() {
            match groups.iter_mut().find(|(name, _)| *name == task.group) {
                Some((_, tasks)) => tasks.push(index),
                None => groups.push((task.group, vec![index])),
            }
        }
        for (group, tasks) in groups {
            let mut grid = column()
                .gap(px(4.))
                .p(px(4.))
                .rounded(px(12.))
                .bg(s::frame_bg());
            for pair in tasks.chunks(2) {
                let mut line = row().items_stretch().gap(px(4.));
                for &index in pair {
                    line = line.child(self.task_card(index, cx));
                }
                if pair.len() == 1 {
                    line = line.child(div().flex_1());
                }
                grid = grid.child(line);
            }
            card = card
                .child(
                    div()
                        .pt(px(16.))
                        .pb(px(6.))
                        .px(px(2.))
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(look::muted())
                        .child(group),
                )
                .child(grid);
        }
        card = card.child(
            row()
                .pt(px(20.))
                .justify_end()
                .gap(px(16.))
                .child(
                    look::link("onboarding-first-task-skip", "Skip")
                        .on_click(cx.listener(|this, _, _, cx| this.skip(cx))),
                )
                .child(
                    look::primary("onboarding-start-task", "Start task", true, None)
                        .w_auto()
                        .h(px(34.))
                        .px(px(14.))
                        .text_size(px(13.))
                        .on_click(cx.listener(|this, _, _, cx| this.start_first_task(cx))),
                ),
        );
        div()
            .id("onboarding-first-task-scrim")
            .occlude()
            .size_full()
            .bg(look::scrim())
            .flex()
            .items_center()
            .justify_center()
            .p(px(24.))
            .child(card)
            .into_any_element()
    }

    fn task_card(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let task = STARTER_TASKS[index];
        let selected = index == self.task;
        div()
            .id(("onboarding-task", index))
            .role(Role::RadioButton)
            .aria_label(task.title)
            .aria_selected(selected)
            .tab_index(0)
            .flex_1()
            .min_w_0()
            .p(px(12.))
            .rounded(px(9.))
            .border_1()
            .flex()
            .items_start()
            .gap(px(10.))
            .cursor_pointer()
            .map(|v| {
                if selected {
                    v.bg(look::surface())
                        .border_color(look::hairline())
                        .shadow(vec![BoxShadow {
                            color: hsla(0., 0., 0., 0.06),
                            offset: point(px(0.), px(1.)),
                            blur_radius: px(3.),
                            spread_radius: px(0.),
                            inset: false,
                        }])
                } else {
                    v.border_color(gpui::transparent_black())
                        .hover(|v| v.bg(look::surface().opacity(0.5)))
                }
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.task = index;
                cx.notify();
            }))
            .child(
                icon(task.glyph)
                    .mt(px(2.))
                    .size(px(15.))
                    .text_color(look::text()),
            )
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .line_height(px(18.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(look::text())
                            .child(task.title),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .text_color(look::muted())
                            .line_clamp(2)
                            .child(task.detail),
                    )
                    .child(
                        row().pt(px(6.)).child(
                            div()
                                .px(px(6.))
                                .py(px(1.))
                                .rounded(px(4.))
                                .bg(s::frame_bg())
                                .border_1()
                                .border_color(look::hairline())
                                .text_size(px(11.))
                                .text_color(look::muted())
                                .child(task.tag),
                        ),
                    ),
            )
            .child(look::checkbox(selected, false))
            .into_any_element()
    }
}

impl Render for Onboarding {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = div()
            .id("onboarding")
            .key_context("Onboarding")
            .role(Role::Dialog)
            .aria_label("Set up Zuse")
            .occlude()
            .size_full()
            .text_color(look::text());
        if self.flow.current() == Step::FirstTask {
            return root.child(self.first_task_dialog(window, cx));
        }
        let wide = window.viewport_size().width > px(960.) && !self.choosing_plan(cx);
        let page = palette::rgb(BG);
        let form = column()
            .flex_none()
            .w(if wide { relative(0.5) } else { relative(1.) })
            .h_full()
            .min_w_0()
            .child(self.top_bar(cx))
            .child(
                div()
                    .id("onboarding-form")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .min_h(relative(1.))
                            .w_full()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .px(px(if wide { 48. } else { 24. }))
                            .pt(px(24.))
                            .pb(px(96.))
                            .child(self.form(cx)),
                    ),
            );
        root.flex().bg(page).child(form).when(wide, |v| {
            v.child(
                div()
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .py(px(12.))
                    .pr(px(12.))
                    .child(art::panel()),
            )
        })
    }
}
