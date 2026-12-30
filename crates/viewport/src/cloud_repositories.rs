//! One repository settings component shared by desktop and browser.
use crate::{
    assets::icon,
    cloud_settings::style as cs,
    input::TextInput,
    palette,
    privacy::SensitiveText,
    settings_style as s,
    shell::{BORDER, MUTED, TEXT},
    shell::{column, row},
};
use gpui::{prelude::*, *};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use zuse_protocol::{
    cloud_projects::{CloudProject, GithubCatalog, GithubRepository, ProjectList},
    methods,
};
mod agent_login_binding;
mod agent_recovery;
mod agents;
pub use agents::{ListedAgent, ListedAgentAccounts};
mod base_computer;
mod checkout;
mod connections;
mod environment;
mod form;
mod github;
pub use github::set_github_return_port;
mod image_status;
mod images;
mod machine;
mod onboarding;
mod overview;
mod plan;
mod presentation;
mod repository_palette;
mod repository_setup;
mod secrets;
pub use base_computer::{BaseBuild, BaseComputer, setup_chat_prompt};
pub use checkout::PlanCheckout;
pub use image_status::ImageReadiness;
pub use machine::StartSetupChat;
/// What a running image build is doing, for cards outside Settings.
pub fn phase_label(phase: &str) -> &'static str {
    machine::phase_copy(phase)
}
/// Plain words for an image build's error code.
pub fn build_error_copy(code: &str) -> &'static str {
    machine::error_copy(code)
}
/// How far along a running image build is, by phase.
pub fn phase_fraction(phase: &str) -> f32 {
    machine::build_fraction(phase)
}
pub use onboarding::{
    CloudSetup, FirstChatRepository, GithubIdentityLink, GithubLinkStep, GithubStep, StartChat,
};
gpui::actions!(
    cloud_setup_overlay,
    [CloseRepositoryPicker, CloseImageHistory, SaveChanges]
);
pub type Owner = (String, Option<String>);
/// Delay before the `attempt`th fallback status read while the account feed
/// is disconnected: doubles from `first`, capped at a minute. While the feed
/// is connected, `machine-image` hints replace these reads entirely.
pub(crate) fn fallback_delay(first: std::time::Duration, attempt: u32) -> std::time::Duration {
    first
        .saturating_mul(1u32 << attempt.min(6))
        .min(std::time::Duration::from_secs(60))
}
/// Which part of Cloud setup the panel renders. `All` stacks every group, as
/// the browser's single Cloud page does; the desktop gives each its own page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CloudPage {
    #[default]
    All,
    Overview,
    Repositories,
    Environments,
    Machine,
    Agents,
}
/// Asks the host to show another Cloud page (Overview rows link to them).
#[derive(Clone, Copy, Debug)]
pub struct OpenPage(pub CloudPage);
#[derive(Clone)]
pub enum Request {
    Call {
        id: u64,
        method: &'static str,
        params: Value,
    },
    Cancel {
        id: u64,
    },
}
struct Pending {
    kind: &'static str,
    owner: Owner,
}
pub struct RepositoryPanel {
    agents: agents::AgentView,
    connections: connections::ConnectionsView,
    environment: environment::EnvironmentView,
    machine: machine::MachineView,
    secrets: secrets::SecretsView,
    image: images::ImageView,
    owner: Option<Owner>,
    account_feed_live: bool,
    next: u64,
    pending: BTreeMap<u64, Pending>,
    loaded: bool,
    projects: Vec<CloudProject>,
    github: Option<GithubCatalog>,
    github_operation: Option<Value>,
    github_native: bool,
    github_connection_state: String,
    github_disconnect_confirm: bool,
    github_poll: Option<Task<()>>,
    /// Code from the OAuth browser that confirms a fresh GitHub identity.
    github_code: Entity<TextInput>,
    /// The code field, opened from "Have a code?" when the browser couldn't
    /// hand the code back on its own.
    github_code_open: bool,
    error: Option<String>,
    notice: Option<String>,
    picker: bool,
    /// The open overflow ("…") menu, by its trigger id.
    overflow: Option<SharedString>,
    /// The open menu's trigger and items, for keyboard focus.
    menu_trigger: FocusHandle,
    menu_focus: Vec<FocusHandle>,
    /// The window's size at the last render, to place the unsaved bar.
    viewport: Size<Pixels>,
    usage_only: bool,
    storage_usage: Option<i64>,
    picker_focus: FocusHandle,
    picker_trigger: FocusHandle,
    /// The palette's highlighted entry, and whether to scroll it into view.
    palette_active: Option<repository_palette::Item>,
    palette_reveal: bool,
    palette_scroll: ScrollHandle,
    search: Entity<TextInput>,
    selected: BTreeSet<String>,
    queue: Vec<GithubRepository>,
    /// Repositories being added, by lowercase name, shown before they land.
    adding: BTreeSet<String>,
    /// Every repository the last GitHub catalog listed (lowercase); `None`
    /// until the first arrives. Later arrivals are announced.
    known_repos: Option<BTreeSet<String>>,
    /// Repositories that arrived while the panel was open, marked "new".
    fresh_repos: BTreeSet<String>,
    toast: Option<SharedString>,
    toast_timer: Option<Task<()>>,
    keys: BTreeMap<String, String>,
    /// The one section the unified onboarding shows, while it embeds this panel.
    onboarding_section: Option<CloudPage>,
    /// Onboarding's Link your GitHub step is showing this panel.
    onboarding_link: bool,
    /// The debounced look at whether the image should build by itself.
    image_check: Option<Task<()>>,
    /// The account state of the last automatic build request, so one the
    /// server drops is never requested again in a loop.
    image_auto: Option<(Owner, i64, usize)>,
    /// The host's settled answer to "is this account subscribed?"; `None`
    /// until it knows, when the panel's own entitlement read decides.
    host_subscribed: Option<bool>,
    /// The plan from the account's entitlements, and its billing summary.
    plan_tier: Option<(plan::Tier, bool)>,
    plan_read: bool,
    plan_summary: Option<Value>,
    /// Whether the entitlements read found an active Cloud plan.
    plan_subscribed: Option<bool>,
    /// The plans the server offers, from the entitlements read.
    plan_catalog: Option<zuse_protocol::cloud_billing::plans::PlanCatalog>,
    /// Onboarding's Plan step: checkout and the wait for the plan.
    plan_checkout: checkout::PlanCheckout,
    plan_checkout_key: Option<(&'static str, String)>,
    plan_poll: Option<Task<()>>,
    /// Onboarding asked for the base computer's first build.
    base_requested: bool,
    page: CloudPage,
}
/// Snapshot of what Cloud setup steps are complete, for the Settings overview checklist.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SetupChecklistStatus {
    pub github_connected: bool,
    pub has_repositories: bool,
    pub has_agents: bool,
    pub base_ready: bool,
}

impl RepositoryPanel {
    pub fn setup_checklist_status(&self) -> SetupChecklistStatus {
        let base_ready = matches!(
            self.machine.image_state(),
            Some("ready" | "building" | "queued")
        );
        SetupChecklistStatus {
            github_connected: self.github_connected(),
            has_repositories: !self.projects.is_empty(),
            has_agents: self.agents.any_connected(),
            base_ready,
        }
    }
}

impl EventEmitter<Request> for RepositoryPanel {}
impl EventEmitter<OpenPage> for RepositoryPanel {}
impl EventEmitter<machine::StartSetupChat> for RepositoryPanel {}
impl RepositoryPanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        images::bind_keys(cx);
        let save_binding = KeyBinding::load(
            "secondary-s",
            Box::new(SaveChanges),
            Some(
                gpui::KeyBindingContextPredicate::parse("CloudSettingsPanel")
                    .expect("CloudSettingsPanel predicate")
                    .into(),
            ),
            false,
            None,
            cx,
        )
        .expect("secondary-s keybinding is valid");
        cx.bind_keys([
            KeyBinding::new(
                "escape",
                CloseRepositoryPicker,
                Some("CloudRepositoryPicker"),
            ),
            KeyBinding::new("escape", CloseImageHistory, Some("CloudImageHistory")),
            save_binding,
        ]);
        let search = cx.new(|cx| {
            TextInput::new("Search repositories", window, cx).with_single_line_metrics(13., 18.)
        });
        cx.observe(&search, |_, _, cx| cx.notify()).detach();
        let github_code =
            cx.new(|cx| TextInput::new("Code from your browser", window, cx).with_sensitive_text());
        cx.observe(&github_code, |_, _, cx| cx.notify()).detach();
        Self {
            agents: agents::AgentView::new(window, cx),
            connections: connections::ConnectionsView::new(window, cx),
            environment: environment::EnvironmentView::new(window, cx),
            machine: machine::MachineView::new(window, cx),
            secrets: secrets::SecretsView::new(window, cx),
            image: Default::default(),
            owner: None,
            account_feed_live: false,
            next: 0,
            pending: BTreeMap::new(),
            loaded: false,
            projects: vec![],
            github: None,
            github_operation: None,
            github_native: false,
            github_connection_state: String::new(),
            github_disconnect_confirm: false,
            github_poll: None,
            github_code,
            github_code_open: false,
            error: None,
            notice: None,
            picker: false,
            overflow: None,
            menu_trigger: cx.focus_handle(),
            menu_focus: (0..8).map(|_| cx.focus_handle()).collect(),
            viewport: Size::default(),
            usage_only: false,
            storage_usage: None,
            picker_focus: cx.focus_handle(),
            picker_trigger: cx.focus_handle(),
            palette_active: None,
            palette_reveal: false,
            palette_scroll: ScrollHandle::new(),
            search,
            selected: BTreeSet::new(),
            queue: vec![],
            adding: BTreeSet::new(),
            known_repos: None,
            fresh_repos: BTreeSet::new(),
            toast: None,
            toast_timer: None,
            keys: BTreeMap::new(),
            onboarding_section: None,
            onboarding_link: false,
            image_check: None,
            image_auto: None,
            host_subscribed: None,
            plan_tier: None,
            plan_read: false,
            plan_summary: None,
            plan_subscribed: None,
            plan_catalog: None,
            plan_checkout: Default::default(),
            plan_checkout_key: None,
            plan_poll: None,
            base_requested: false,
            page: CloudPage::All,
        }
    }
    /// Cmd/Ctrl+S: save whichever form on this page has edits.
    fn save_changes(&mut self, cx: &mut Context<Self>) {
        match self.page {
            CloudPage::Agents => {
                if self.policy_dirty(cx) {
                    self.save_policy(cx);
                }
            }
            CloudPage::Machine => self.save_machine_page(cx),
            _ => {
                if self.environment_dirty(cx) && self.environment.editable() {
                    self.save_environment(cx);
                } else if self.page == CloudPage::All {
                    self.save_machine_page(cx);
                }
            }
        }
    }
    pub fn set_page(&mut self, page: CloudPage, cx: &mut Context<Self>) {
        if self.page != page {
            self.page = page;
            self.picker = false;
            cx.notify();
        }
    }
    pub fn bind_owner(&mut self, owner: Option<Owner>, cx: &mut Context<Self>) {
        if self.owner == owner {
            return;
        }
        for id in self.pending.keys() {
            cx.emit(Request::Cancel { id: *id });
        }
        self.pending.clear();
        self.image = Default::default();
        self.agents.reset(cx);
        self.connections.reset(cx);
        self.environment.reset(cx);
        self.machine.reset(cx);
        self.secrets.reset(cx);
        self.storage_usage = None;
        self.image_check = None;
        self.image_auto = None;
        self.plan_tier = None;
        self.plan_read = false;
        self.plan_summary = None;
        self.plan_subscribed = None;
        self.plan_catalog = None;
        self.plan_checkout = Default::default();
        self.plan_checkout_key = None;
        self.plan_poll = None;
        self.base_requested = false;
        self.owner = owner;
        self.loaded = false;
        self.projects.clear();
        self.github = None;
        self.github_operation = None;
        self.github_native = false;
        self.github_connection_state.clear();
        self.github_disconnect_confirm = false;
        self.github_poll = None;
        self.error = None;
        self.notice = None;
        self.picker = false;
        self.overflow = None;
        self.palette_active = None;
        self.selected.clear();
        self.queue.clear();
        self.adding.clear();
        self.known_repos = None;
        self.fresh_repos.clear();
        self.toast = None;
        self.toast_timer = None;
        self.keys.clear();
        self.search
            .update(cx, |s, cx| s.set_value(String::new(), cx));
        // A code typed for one account's GitHub operation never carries over.
        self.github_code_open = false;
        self.github_code
            .update(cx, |s, cx| s.set_value(String::new(), cx));
        cx.notify();
    }
    pub fn set_usage(&mut self, usage: bool, cost: Option<i64>, cx: &mut Context<Self>) -> bool {
        if self.storage_usage != cost {
            self.storage_usage = cost;
            cx.notify();
        }
        if self.usage_only != usage {
            self.usage_only = usage;
            if usage && self.loaded {
                self.refresh_image(cx);
            }
            cx.notify();
        }
        if usage && !self.loaded && self.owner.is_some() {
            self.refresh(cx);
        }
        self.image.has_storage()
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
        params["expectedAccountId"] = json!(owner.0);
        params["expectedOrganizationId"] = json!(owner.1);
        self.next += 1;
        let id = self.next;
        self.pending.insert(id, Pending { kind, owner });
        cx.emit(Request::Call { id, method, params });
    }
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.repository_busy() || self.owner.is_none() {
            return;
        }
        self.loaded = true;
        self.error = None;
        self.call("list", methods::CLOUD_PROJECTS, json!({}), cx);
        self.call("github", methods::CLOUD_GITHUB, json!({}), cx);
        self.call("agents", methods::CLOUD_AGENT_CONNECTIONS, json!({}), cx);
        self.load_connections(cx);
        self.load_machine(cx);
        self.refresh_image(cx);
        self.call(
            "plan-entitlements",
            methods::CLOUD_BILLING_ENTITLEMENTS,
            json!({}),
            cx,
        );
        self.call(
            "plan-summary",
            methods::CLOUD_BILLING_SUMMARY,
            json!({}),
            cx,
        );
        cx.notify();
    }
    /// The host's settled subscription answer (`None` while it is still
    /// checking); decides whether the image may build by itself.
    pub fn set_cloud_subscribed(&mut self, subscribed: Option<bool>, cx: &mut Context<Self>) {
        if self.host_subscribed != subscribed {
            self.host_subscribed = subscribed;
            self.plan_arrived(cx);
            cx.notify();
        }
    }
    /// Subscribed when the host says so, or when this panel's own plan read
    /// has found a plan.
    fn cloud_subscribed(&self) -> bool {
        self.host_subscribed == Some(true)
            || self.plan_subscribed == Some(true)
            || (self.plan_read && self.plan_tier.is_some())
    }
    pub(crate) fn plan_glance(&self) -> Option<plan::PlanGlance> {
        let (tier, trial) = self.plan_tier?;
        Some(plan::PlanGlance::new(
            tier,
            trial,
            self.plan_summary.as_ref(),
        ))
    }
    fn receive_plan(&mut self, kind: &str, result: Result<Value, String>, owner: &Owner) {
        // Plan reads only decorate Overview and the Machine page; a failed
        // read never surfaces as a page error.
        let Ok(value) = result else {
            if kind == "plan-entitlements" {
                self.plan_read = true;
                self.plan_subscribed = self.plan_subscribed.or(Some(false));
            }
            return;
        };
        if value["accountId"].as_str() != Some(owner.0.as_str())
            || value["organizationId"].as_str() != owner.1.as_deref()
        {
            return;
        }
        if kind == "plan-entitlements" {
            self.plan_read = true;
            let now = chrono::Utc::now().timestamp_millis();
            self.plan_tier = plan::tier_from_entitlements(&value["data"], now);
            self.plan_subscribed = Some(
                self.plan_tier.is_some()
                    || zuse_model::cloud_billing::cloud_subscribed(&value["data"], now)
                        == Some(true),
            );
            if let Ok(catalog) = serde_json::from_value(value["data"]["catalog"].clone()) {
                self.plan_catalog = Some(catalog);
            }
        } else {
            self.plan_summary = Some(value["data"].clone());
        }
    }
    pub fn receive(&mut self, id: u64, result: Result<Value, String>, cx: &mut Context<Self>) {
        let Some(pending) = self.pending.remove(&id) else {
            return;
        };
        if self.owner.as_ref() != Some(&pending.owner) {
            return;
        }
        if matches!(pending.kind, "image" | "image-build" | "image-delete") {
            self.receive_image(pending, result, cx);
            return;
        }
        if pending.kind.starts_with("model-") {
            let result = result.and_then(|value| {
                if value["accountId"].as_str() != Some(pending.owner.0.as_str())
                    || value["organizationId"].as_str() != pending.owner.1.as_deref()
                {
                    Err("Your account changed. Refresh to continue.".into())
                } else if pending.kind == "model-catalog" {
                    // `CLOUD_CONTEXT` answers unwrapped.
                    Ok(value)
                } else {
                    Ok(value["data"].clone())
                }
            });
            self.receive_connections(pending.kind, result, cx);
            return;
        }
        if pending.kind == "plan-checkout" {
            let result = result.and_then(|value| {
                if value["accountId"].as_str() != Some(pending.owner.0.as_str())
                    || value["organizationId"].as_str() != pending.owner.1.as_deref()
                {
                    Err("Your account changed. Refresh to continue.".into())
                } else {
                    Ok(value)
                }
            });
            self.receive_plan_checkout(result, cx);
            return;
        }
        if pending.kind.starts_with("plan-") {
            self.receive_plan(pending.kind, result, &pending.owner);
            self.plan_arrived(cx);
            cx.notify();
            return;
        }
        let value = match result {
            Ok(v) => v,
            Err(e) => {
                if pending.kind.starts_with("secret-") {
                    self.secrets.error = Some(e);
                    cx.notify();
                    return;
                }
                if pending.kind.starts_with("environment") {
                    self.environment.error = Some(e);
                    cx.notify();
                    return;
                }
                if pending.kind.starts_with("machine") {
                    self.machine.error = Some(e);
                    cx.notify();
                    return;
                }
                if pending.kind.starts_with("agent") {
                    self.agents.request_failed(pending.kind);
                    self.agents.error = Some(e);
                    self.agents.poll = None;
                    cx.notify();
                    return;
                }
                self.error = Some(e);
                self.queue.clear();
                self.adding.clear();
                // A failed add doesn't start a setup chat later on its own.
                self.machine.setup_after_add = false;
                self.machine.setup_repository = None;
                cx.notify();
                return;
            }
        };
        if value["accountId"].as_str() != Some(pending.owner.0.as_str())
            || value["organizationId"].as_str() != pending.owner.1.as_deref()
        {
            self.error = Some("Your account changed. Refresh repositories.".into());
            self.queue.clear();
            self.adding.clear();
            cx.notify();
            return;
        }
        let data = value["data"].clone();
        if pending.kind.starts_with("secret-") {
            self.receive_workload_secrets(pending.kind, data, cx);
            return;
        }
        if pending.kind.starts_with("environment") {
            let saved = matches!(pending.kind, "environment-save" | "environment-restore");
            self.receive_environment(data, pending.kind == "environment-restore", cx);
            // A save answers with the new version only; read it again for
            // its history.
            if let Some(project) = self.environment.project.clone().filter(|_| saved) {
                self.call(
                    "environment-read",
                    methods::CLOUD_PROJECT_ENVIRONMENT,
                    json!({"projectId":project}),
                    cx,
                );
            }
            return;
        }
        if pending.kind.starts_with("machine") {
            self.receive_machine(data, cx);
            // Automatic requests say nothing; the image row shows progress.
            if matches!(pending.kind, "machine-init" | "machine-auto") {
                self.machine.notice = None;
            }
            return;
        }
        if pending.kind.starts_with("agent") {
            self.receive_agents(pending.kind, data, cx);
            return;
        }
        match pending.kind {
            "github-install" => self.github_started(data, cx),
            "github-status" => self.github_status(data, cx),
            "github-select" | "github-confirm" | "github-cancel" | "github-disconnect" => {
                self.github_operation = None;
                self.github_poll = None;
                self.github_code_open = false;
                self.github_code
                    .update(cx, |input, cx| input.set_value(String::new(), cx));
                self.notice = Some(
                    if matches!(pending.kind, "github-select" | "github-confirm") {
                        "GitHub connected. Choose your repositories below."
                    } else if pending.kind == "github-disconnect" {
                        "GitHub disconnected."
                    } else {
                        "GitHub connection cancelled."
                    }
                    .into(),
                );
                self.refresh(cx);
            }
            "list" => match serde_json::from_value::<ProjectList>(data) {
                Ok(list) => {
                    self.projects = list.projects;
                    self.bind_environment(cx);
                    self.schedule_image_check(cx);
                }
                Err(_) => {
                    self.error =
                        Some("Repository list is unavailable. Refresh and try again.".into())
                }
            },
            "github" => {
                self.github_native = data["nativeAuthority"] == true;
                self.github_connection_state =
                    data["connectionState"].as_str().unwrap_or("").to_owned();
                self.github_disconnect_confirm = false;
                match serde_json::from_value::<GithubCatalog>(data) {
                    Ok(github) => {
                        self.note_catalog(&github, cx);
                        self.github = Some(github);
                    }
                    Err(_) => {
                        self.error = Some(
                            "GitHub repository list is unavailable. Refresh and try again.".into(),
                        )
                    }
                }
            }
            "connect" | "remove" => match serde_json::from_value::<CloudProject>(data) {
                Ok(project) => {
                    self.refresh_image(cx);
                    if pending.kind == "remove" {
                        self.projects.retain(|p| p.project_id != project.project_id);
                        self.notice =
                            Some("Repository removed. Existing chats are preserved.".into());
                    } else {
                        let identity = project
                            .repository_identity
                            .replace("github.com/", "")
                            .to_lowercase();
                        self.keys.remove(&identity);
                        self.adding.remove(&identity);
                        self.projects.retain(|p| p.project_id != project.project_id);
                        self.notice = Some("Repository added.".into());
                        if self.machine.setup_after_add && self.machine.setup_repository.is_none() {
                            // The first one picked is added first.
                            self.machine.setup_repository =
                                Some(machine::StartSetupChat::on(&project));
                        }
                        self.projects.push(project);
                        self.connect_next(cx);
                        // Start once every picked repository is in.
                        if self.machine.setup_after_add
                            && self.queue.is_empty()
                            && !self.pending.values().any(|p| p.kind == "connect")
                            && let Some(start) = self.machine.setup_repository.take()
                        {
                            self.machine.setup_after_add = false;
                            cx.emit(start);
                        }
                    }
                    self.bind_environment(cx);
                    // The server rebuilds the image for the new repository
                    // set; refresh its status once the last one lands.
                    if self.queue.is_empty()
                        && !self
                            .pending
                            .values()
                            .any(|p| p.kind == "connect" || p.kind.starts_with("machine"))
                    {
                        self.load_machine(cx);
                    }
                }
                Err(_) => {
                    self.error = Some(
                        "The repository result could not be verified. Refresh before retrying."
                            .into(),
                    );
                    self.queue.clear();
                    self.adding.clear();
                }
            },
            _ => {}
        }
        cx.notify();
    }
    pub fn interrupted(&mut self, cx: &mut Context<Self>) {
        self.pending.clear();
        self.queue.clear();
        self.adding.clear();
        self.image.interrupted();
        self.error =
            Some("Account connection interrupted. Refresh to check repository changes.".into());
        cx.notify();
    }
    fn repository_busy(&self) -> bool {
        self.pending.values().any(|p| {
            matches!(
                p.kind,
                "list"
                    | "github"
                    | "github-install"
                    | "github-select"
                    | "github-confirm"
                    | "github-cancel"
                    | "github-disconnect"
                    | "connect"
                    | "remove"
            )
        })
    }
    fn can_manage(&self) -> bool {
        self.owner.as_ref().is_some_and(|(_, org)| {
            org.is_none()
                || self
                    .github
                    .as_ref()
                    .and_then(|g| g.can_manage_installations)
                    == Some(true)
        })
    }
    fn connect_next(&mut self, cx: &mut Context<Self>) {
        let Some(repo) = self.queue.pop() else {
            return;
        };
        let key = self
            .keys
            .entry(repo.name_with_owner.to_lowercase())
            .or_insert_with(|| uuid::Uuid::new_v4().to_string())
            .clone();
        self.call("connect",methods::CLOUD_PROJECT_CONNECT,json!({"repositoryUrl":repo.https_url,"defaultBranch":repo.default_branch,"visibility":if repo.is_private{"private"}else{"public"},"idempotencyKey":key}),cx);
    }
}
