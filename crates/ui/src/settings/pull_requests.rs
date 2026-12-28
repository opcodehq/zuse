//! Settings → Git & pull requests: commit identity, branch naming, pull request
//! defaults (with personal overrides and organization defaults), review bot
//! allowlist, local auto-fix, and Zuse Review.

use gpui::{
    AnyElement, Context, Entity, EventEmitter, SharedString, Subscription, Task, Window, div,
    prelude::*, px,
};
use serde_json::json;
use zuse_protocol::code_review::ReviewBackend;
use zuse_protocol::pull_request_links::EventAction;
use zuse_protocol::pull_request_settings::{
    BranchNaming, CommitAuthorMode, DEFAULT_MERGE_CONFLICT_MAX_THREAD_AGE_DAYS,
    GitIdentitySettings, GitPrSettingsBundle, MAX_MERGE_CONFLICT_THREAD_AGE_DAYS,
    PullRequestOpenAs, PullRequestPolicyOverrides, PullRequestPolicySettings, PullRequestSettings,
    ReviewBotEntry, normalize_bot_login, normalize_prefix,
};
use zuse_protocol::{AgentAccount, AgentAuthKind, HarnessId, Model};
use zuse_rpc::methods;
use zuse_viewport::input::TextInput;

use crate::popover;
use crate::settings::widgets;
use crate::state::AppState;
use crate::theme::Theme;

#[derive(Debug, Clone)]
pub enum PullRequestsEvent {
    Changed(PullRequestSettings),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScopeTab {
    You,
    Org,
}

#[derive(Clone, Copy)]
enum Flag {
    BotComments,
    AutoReview,
    FixFindings,
}

/// Reviewer availability on the engine's computer. Unknown stays hidden so
/// the frame never flashes in and back out.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reviewer {
    Unknown,
    Available,
    Unavailable,
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct PendingDevicePrompt {
    user_code: String,
    verification_uri: String,
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct GitHubAppStatus {
    enabled: bool,
    signed_in: bool,
    pending: Option<PendingDevicePrompt>,
    error: Option<String>,
}

pub struct PullRequestsPage {
    state: Entity<AppState>,
    scroll: widgets::PageScroll,
    settings: PullRequestSettings,
    tab: ScopeTab,
    cloud: Option<GitPrSettingsBundle>,
    cloud_error: Option<String>,
    reviewer: Reviewer,
    github_app: GitHubAppStatus,
    github_app_busy: bool,
    github_app_copied: bool,
    github_app_poll: Option<Task<()>>,
    accounts: Vec<AgentAccount>,
    models: Vec<Model>,
    models_for: Option<ReviewBackend>,
    prefix: Option<Entity<TextInput>>,
    _prefix: Option<Subscription>,
    email: Option<Entity<TextInput>>,
    _email: Option<Subscription>,
    conflict_age: Option<Entity<TextInput>>,
    _conflict_age: Option<Subscription>,
    org_conflict_age: Option<Entity<TextInput>>,
    _org_conflict_age: Option<Subscription>,
    bot_input: Option<Entity<TextInput>>,
    commit_author_select: widgets::SelectState,
    naming_select: widgets::SelectState,
    open_as_select: widgets::SelectState,
    open_in_zuse_select: widgets::SelectState,
    human_feedback_select: widgets::SelectState,
    ci_results_select: widgets::SelectState,
    conflict_response_select: widgets::SelectState,
    review_bot_feedback_select: widgets::SelectState,
    auto_fix_select: widgets::SelectState,
    account_select: widgets::SelectState,
    model_select: widgets::SelectState,
    load: Option<Task<()>>,
    model_load: Option<Task<()>>,
    save_task: Option<Task<()>>,
}

impl EventEmitter<PullRequestsEvent> for PullRequestsPage {}

fn harness(backend: ReviewBackend) -> HarnessId {
    match backend {
        ReviewBackend::Codex => HarnessId::Codex,
        ReviewBackend::Claude => HarnessId::ClaudeCode,
    }
}

fn backend_name(backend: ReviewBackend) -> &'static str {
    match backend {
        ReviewBackend::Codex => "Codex",
        ReviewBackend::Claude => "Claude",
    }
}

fn action_label(action: EventAction) -> &'static str {
    match action {
        EventAction::Wake => "React",
        EventAction::Context => "Context",
        EventAction::Ignore => "Ignore",
    }
}

const ACTION_CHOICES: [EventAction; 3] =
    [EventAction::Wake, EventAction::Context, EventAction::Ignore];

fn open_as_label(open_as: PullRequestOpenAs) -> &'static str {
    match open_as {
        PullRequestOpenAs::Ready => "Ready for review",
        PullRequestOpenAs::Draft => "Draft",
    }
}

fn shown_label(shown: bool) -> &'static str {
    if shown { "Shown" } else { "Hidden" }
}

fn format_seen(seen_at: Option<i64>) -> String {
    let Some(ms) = seen_at else {
        return "—".into();
    };
    let now = chrono::Utc::now().timestamp_millis();
    let diff_secs = (now - ms).max(0) / 1000;
    if diff_secs < 60 {
        "Just now".into()
    } else if diff_secs < 3600 {
        format!("{}m ago", diff_secs / 60)
    } else if diff_secs < 86_400 {
        format!("{}h ago", diff_secs / 3600)
    } else {
        format!("{}d ago", diff_secs / 86_400)
    }
}

impl PullRequestsPage {
    pub fn new(
        state: Entity<AppState>,
        settings: PullRequestSettings,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut page = Self {
            state,
            scroll: widgets::PageScroll::default(),
            settings,
            tab: ScopeTab::You,
            cloud: None,
            cloud_error: None,
            reviewer: Reviewer::Unknown,
            github_app: GitHubAppStatus::default(),
            github_app_busy: false,
            github_app_copied: false,
            github_app_poll: None,
            accounts: Vec::new(),
            models: Vec::new(),
            models_for: None,
            prefix: None,
            _prefix: None,
            email: None,
            _email: None,
            conflict_age: None,
            _conflict_age: None,
            org_conflict_age: None,
            _org_conflict_age: None,
            bot_input: None,
            commit_author_select: Default::default(),
            naming_select: Default::default(),
            open_as_select: Default::default(),
            open_in_zuse_select: Default::default(),
            human_feedback_select: Default::default(),
            ci_results_select: Default::default(),
            conflict_response_select: Default::default(),
            review_bot_feedback_select: Default::default(),
            auto_fix_select: Default::default(),
            account_select: Default::default(),
            model_select: Default::default(),
            load: None,
            model_load: None,
            save_task: None,
        };
        // Auto-fix is shared with Settings → General; follow it there too.
        cx.observe_global::<super::SettingsStore>(|_: &mut Self, cx| cx.notify())
            .detach();
        page.refresh(cx);
        page
    }

    pub(crate) fn sync_settings(&mut self, settings: &PullRequestSettings, cx: &mut Context<Self>) {
        if &self.settings != settings {
            self.settings = settings.clone();
            cx.notify();
        }
    }

    pub fn dismiss_on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.github_app.pending.is_some() {
            self.cancel_github_app_sign_in(cx);
            return true;
        }
        for reach in [
            (|p: &mut Self| &mut p.commit_author_select)
                as fn(&mut Self) -> &mut widgets::SelectState,
            |p: &mut Self| &mut p.naming_select,
            |p: &mut Self| &mut p.open_as_select,
            |p: &mut Self| &mut p.open_in_zuse_select,
            |p: &mut Self| &mut p.human_feedback_select,
            |p: &mut Self| &mut p.ci_results_select,
            |p: &mut Self| &mut p.conflict_response_select,
            |p: &mut Self| &mut p.review_bot_feedback_select,
            |p: &mut Self| &mut p.auto_fix_select,
            |p: &mut Self| &mut p.account_select,
            |p: &mut Self| &mut p.model_select,
        ] {
            if reach(self).is_open() {
                widgets::close_select(self, reach, cx);
                return true;
            }
        }
        false
    }

    fn change(&mut self, edit: impl FnOnce(&mut PullRequestSettings), cx: &mut Context<Self>) {
        edit(&mut self.settings);
        cx.emit(PullRequestsEvent::Changed(self.settings.clone()));
        cx.notify();
    }

    fn toggle(&mut self, flag: Flag, cx: &mut Context<Self>) {
        self.change(
            |s| {
                let value = match flag {
                    Flag::BotComments => &mut s.act_on_bot_comments,
                    Flag::AutoReview => &mut s.auto_review,
                    Flag::FixFindings => &mut s.fix_review_findings,
                };
                *value = !*value;
            },
            cx,
        );
    }

    fn sync_local_from_cloud(&mut self, bundle: &GitPrSettingsBundle, cx: &mut Context<Self>) {
        self.settings.commit_author = bundle.effective.git.commit_author;
        self.settings.commit_email = bundle.effective.git.commit_email.clone();
        self.settings.branch_prefix = bundle.effective.git.branch_prefix.clone();
        self.settings.open_as = bundle.effective.policy.open_as;
        self.settings.open_in_zuse_button = bundle.effective.policy.open_in_zuse_button;
        self.settings.human_feedback = bundle.effective.policy.human_feedback;
        self.settings.ci_results = bundle.effective.policy.ci_results;
        self.settings.conflict_response = bundle.effective.policy.conflict_response;
        self.settings.merge_conflict_max_thread_age_days =
            bundle.effective.policy.merge_conflict_max_thread_age_days;
        self.settings.review_bot_feedback = bundle.effective.policy.review_bot_feedback;
        self.settings.review_bots = bundle.effective.policy.review_bots.clone();
        if let Some(input) = &self.prefix {
            let value = self.settings.branch_prefix.clone();
            input.update(cx, |i, cx| {
                if i.value(cx) != value {
                    i.set_value(value, cx);
                }
            });
        }
        if let Some(input) = &self.email {
            let value = self.settings.commit_email.clone().unwrap_or_default();
            input.update(cx, |i, cx| {
                if i.value(cx) != value {
                    i.set_value(value, cx);
                }
            });
        }
        cx.emit(PullRequestsEvent::Changed(self.settings.clone()));
    }

    fn save_personal_cloud(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let Some(bundle) = self.cloud.clone() else {
            return;
        };
        let personal_git = GitIdentitySettings {
            commit_author: self.settings.commit_author,
            commit_email: self.settings.commit_email.clone(),
            branch_prefix: self.settings.branch_prefix.clone(),
        };
        let personal_overrides = if bundle.in_org {
            bundle.personal_overrides.clone()
        } else {
            PullRequestPolicyOverrides {
                open_as: Some(self.settings.open_as),
                open_in_zuse_button: Some(self.settings.open_in_zuse_button),
                human_feedback: Some(self.settings.human_feedback),
                ci_results: Some(self.settings.ci_results),
                conflict_response: Some(self.settings.conflict_response),
                merge_conflict_max_thread_age_days: Some(
                    self.settings.merge_conflict_max_thread_age_days,
                ),
                review_bot_feedback: Some(self.settings.review_bot_feedback),
                review_bots: Some(self.settings.review_bots.clone()),
            }
        };
        if let Some(cloud) = &mut self.cloud {
            cloud.personal_git = personal_git.clone();
            cloud.personal_overrides = personal_overrides.clone();
            cloud.effective.git = personal_git.clone();
            cloud.effective.policy = personal_overrides.resolve(cloud.org_defaults.as_ref());
        }
        self.cloud_error = None;
        self.save_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(
                    methods::SET_PERSONAL_GIT_PR_SETTINGS,
                    json!({
                        "personalGit": personal_git,
                        "personalOverrides": personal_overrides,
                    }),
                )
                .await;
            let _ = this.update(cx, |page, cx| {
                match result {
                    Ok(value) => {
                        let data = value.get("data").unwrap_or(&value);
                        if let Ok(bundle) =
                            serde_json::from_value::<GitPrSettingsBundle>(data.clone())
                        {
                            page.cloud = Some(bundle);
                            page.cloud_error = None;
                        }
                    }
                    Err(err) => {
                        page.cloud_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn save_org_cloud(&mut self, org_defaults: PullRequestPolicySettings, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        if let Some(cloud) = &mut self.cloud {
            cloud.org_defaults = Some(org_defaults.clone());
            cloud.effective.policy = cloud.personal_overrides.resolve(Some(&org_defaults));
        }
        self.cloud_error = None;
        cx.notify();
        self.save_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(
                    methods::SET_ORG_GIT_PR_SETTINGS,
                    json!({ "orgDefaults": org_defaults }),
                )
                .await;
            let _ = this.update(cx, |page, cx| {
                match result {
                    Ok(value) => {
                        let data = value.get("data").unwrap_or(&value);
                        if let Ok(bundle) =
                            serde_json::from_value::<GitPrSettingsBundle>(data.clone())
                        {
                            page.cloud = Some(bundle);
                            page.cloud_error = None;
                        }
                    }
                    Err(err) => {
                        page.cloud_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn update_personal_override(
        &mut self,
        edit: impl FnOnce(&mut PullRequestPolicyOverrides, &mut PullRequestSettings),
        cx: &mut Context<Self>,
    ) {
        let mut overrides = self
            .cloud
            .as_ref()
            .map(|c| c.personal_overrides.clone())
            .unwrap_or_default();
        edit(&mut overrides, &mut self.settings);
        if let Some(cloud) = &mut self.cloud {
            cloud.personal_overrides = overrides;
            cloud.effective.policy = cloud
                .personal_overrides
                .resolve(cloud.org_defaults.as_ref());
        }
        cx.emit(PullRequestsEvent::Changed(self.settings.clone()));
        self.save_personal_cloud(cx);
        cx.notify();
    }

    fn add_review_bot(&mut self, for_org: bool, cx: &mut Context<Self>) {
        let Some(input) = self.bot_input.clone() else {
            return;
        };
        let raw = input.read(cx).value(cx);
        let Some(login) = normalize_bot_login(&raw) else {
            return;
        };
        input.update(cx, |i, cx| i.set_value(String::new(), cx));
        if for_org {
            let mut org = self
                .cloud
                .as_ref()
                .and_then(|c| c.org_defaults.clone())
                .unwrap_or_default();
            if !org
                .review_bots
                .iter()
                .any(|b| b.login.eq_ignore_ascii_case(&login))
            {
                org.review_bots.push(ReviewBotEntry {
                    login,
                    seen_at: None,
                });
                self.save_org_cloud(org, cx);
            }
        } else {
            if !self
                .settings
                .review_bots
                .iter()
                .any(|b| b.login.eq_ignore_ascii_case(&login))
            {
                self.settings.review_bots.push(ReviewBotEntry {
                    login,
                    seen_at: None,
                });
                cx.emit(PullRequestsEvent::Changed(self.settings.clone()));
                self.save_personal_cloud(cx);
                cx.notify();
            }
        }
    }

    fn remove_review_bot(&mut self, for_org: bool, login: &str, cx: &mut Context<Self>) {
        if for_org {
            let mut org = self
                .cloud
                .as_ref()
                .and_then(|c| c.org_defaults.clone())
                .unwrap_or_default();
            org.review_bots
                .retain(|b| !b.login.eq_ignore_ascii_case(login));
            self.save_org_cloud(org, cx);
        } else {
            self.settings
                .review_bots
                .retain(|b| !b.login.eq_ignore_ascii_case(login));
            cx.emit(PullRequestsEvent::Changed(self.settings.clone()));
            self.save_personal_cloud(cx);
            cx.notify();
        }
    }

    /// Reviewer availability, cloud Git/PR settings, and accounts a review may run on.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        self.load = Some(cx.spawn(async move |this, cx| {
            let setup = engine
                .client()
                .call(methods::GET_CODE_REVIEW_SETUP, json!({}))
                .await;
            let cloud_settings = engine
                .client()
                .call(methods::GET_GIT_PR_SETTINGS, json!({}))
                .await
                .ok()
                .and_then(|value| {
                    let data = value.get("data").unwrap_or(&value);
                    serde_json::from_value::<GitPrSettingsBundle>(data.clone()).ok()
                });
            let mut github_app = engine
                .client()
                .call(methods::GET_GITHUB_APP_STATUS, json!({}))
                .await
                .ok()
                .and_then(|value| serde_json::from_value::<GitHubAppStatus>(value).ok());
            if github_app.is_none() {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(2))
                    .await;
                github_app = engine
                    .client()
                    .call(methods::GET_GITHUB_APP_STATUS, json!({}))
                    .await
                    .ok()
                    .and_then(|value| serde_json::from_value::<GitHubAppStatus>(value).ok());
            }
            let accounts = engine
                .client()
                .call(methods::LIST_AGENT_ACCOUNTS, json!({"forceUsage": false}))
                .await
                .ok()
                .and_then(|value| serde_json::from_value::<Vec<AgentAccount>>(value).ok())
                .unwrap_or_default();
            let _ = this.update(cx, |page, cx| {
                page.reviewer = match setup {
                    Ok(value) if value["installed"] == true => Reviewer::Available,
                    _ => Reviewer::Unavailable,
                };
                if let Some(bundle) = cloud_settings {
                    page.sync_local_from_cloud(&bundle, cx);
                    page.cloud = Some(bundle);
                }
                if let Some(github_app) = github_app {
                    let should_poll = github_app.pending.is_some();
                    page.github_app = github_app;
                    if should_poll {
                        page.start_github_app_poll(cx);
                    }
                }
                page.accounts = accounts;
                page.load_models(cx);
                cx.notify();
            });
        }));
    }

    fn start_github_app_sign_in(&mut self, cx: &mut Context<Self>) {
        if self.github_app_busy {
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        self.github_app_busy = true;
        self.github_app_copied = false;
        self.github_app.error = None;
        cx.notify();
        self.github_app_poll = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::START_GITHUB_APP_SIGN_IN, json!({}))
                .await;
            let _ = this.update(cx, |page, cx| {
                page.github_app_busy = false;
                match result.map_err(|e| e.to_string()).and_then(|v| {
                    serde_json::from_value::<PendingDevicePrompt>(v).map_err(|e| e.to_string())
                }) {
                    Ok(prompt) => {
                        page.github_app.pending = Some(prompt);
                        page.github_app.error = None;
                        page.start_github_app_poll(cx);
                    }
                    Err(err) => {
                        page.github_app.pending = None;
                        page.github_app.error = Some(err);
                    }
                }
                cx.notify();
            });
        }));
    }

    fn start_github_app_poll(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        self.github_app_poll = Some(cx.spawn(async move |this, cx| {
            let mut consecutive_failures = 0u32;
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(2))
                    .await;
                let status = engine
                    .client()
                    .call(methods::GET_GITHUB_APP_STATUS, json!({}))
                    .await
                    .ok()
                    .and_then(|v| serde_json::from_value::<GitHubAppStatus>(v).ok());
                let Some(status) = status else {
                    consecutive_failures = consecutive_failures.saturating_add(1);
                    if consecutive_failures >= 5 {
                        let _ = this.update(cx, |page, cx| {
                            page.github_app.pending = None;
                            page.github_app.error = Some(
                                "Lost connection while waiting for GitHub approval. Try again."
                                    .into(),
                            );
                            cx.notify();
                        });
                        break;
                    }
                    continue;
                };
                consecutive_failures = 0;
                let keep_going = status.pending.is_some();
                let updated = this.update(cx, |page, cx| {
                    page.github_app = status;
                    cx.notify();
                });
                if updated.is_err() || !keep_going {
                    break;
                }
            }
        }));
    }

    fn cancel_github_app_sign_in(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        self.github_app_poll = None;
        self.github_app.pending = None;
        self.github_app.error = None;
        cx.notify();
        cx.spawn(async move |_, _| {
            let _ = engine
                .client()
                .call(methods::CANCEL_GITHUB_APP_SIGN_IN, json!({}))
                .await;
        })
        .detach();
    }

    fn sign_out_github_app(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        self.github_app_poll = None;
        self.github_app.signed_in = false;
        self.github_app.pending = None;
        self.github_app.error = None;
        cx.notify();
        cx.spawn(async move |_, _| {
            let _ = engine
                .client()
                .call(methods::SIGN_OUT_GITHUB_APP, json!({}))
                .await;
        })
        .detach();
    }

    fn load_models(&mut self, cx: &mut Context<Self>) {
        let backend = self.settings.review_backend;
        if self.models_for == Some(backend) || self.reviewer != Reviewer::Available {
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        self.models_for = Some(backend);
        self.models.clear();
        self.model_load = Some(cx.spawn(async move |this, cx| {
            let models = engine
                .client()
                .call(
                    methods::LIST_MODELS,
                    json!({"harness": harness(backend), "force": false}),
                )
                .await
                .ok()
                .and_then(|value| serde_json::from_value::<Vec<Model>>(value).ok())
                .unwrap_or_default();
            let _ = this.update(cx, |page, cx| {
                if page.models_for == Some(backend) {
                    page.models = models;
                    cx.notify();
                }
            });
        }));
    }

    /// Subscription accounts only: API-key accounts would bill per token.
    fn usable_accounts(&self) -> impl Iterator<Item = &AgentAccount> {
        self.accounts
            .iter()
            .filter(|a| a.auth_kind != Some(AgentAuthKind::ApiKey) && (a.switchable || a.active))
    }

    /// Every (provider, account) a review can run on: each saved account,
    /// or the computer's own login for a provider with none saved.
    fn account_choices(&self) -> Vec<(ReviewBackend, Option<String>, String)> {
        [ReviewBackend::Codex, ReviewBackend::Claude]
            .into_iter()
            .flat_map(|backend| {
                let own: Vec<_> = self
                    .usable_accounts()
                    .filter(|a| a.harness == harness(backend))
                    .map(|a| {
                        let who = a
                            .email
                            .clone()
                            .or_else(|| a.display_name.clone())
                            .unwrap_or_else(|| "saved account".into());
                        (backend, Some(a.id.clone()), who)
                    })
                    .collect();
                if own.is_empty() {
                    vec![(backend, None, "this computer's login".to_owned())]
                } else {
                    own
                }
            })
            .collect()
    }

    fn prefix_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<TextInput> {
        if let Some(input) = &self.prefix {
            return input.clone();
        }
        let current = self.settings.branch_prefix.clone();
        let input = cx.new(|cx| {
            let mut input = TextInput::new("zuse", window, cx);
            input.set_value(current, cx);
            input
        });
        self._prefix = Some(cx.observe(&input, |page, input, cx| {
            let next = normalize_prefix(&input.read(cx).value(cx));
            if next != page.settings.branch_prefix {
                page.change(|s| s.branch_prefix = next, cx);
                page.save_personal_cloud(cx);
            }
        }));
        self.prefix = Some(input.clone());
        input
    }

    fn email_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<TextInput> {
        if let Some(input) = &self.email {
            return input.clone();
        }
        let current = self.settings.commit_email.clone().unwrap_or_default();
        let input = cx.new(|cx| {
            let mut input = TextInput::new("you@company.com", window, cx);
            input.set_value(current, cx);
            input
        });
        self._email = Some(cx.observe(&input, |page, input, cx| {
            let raw = input.read(cx).value(cx);
            let trimmed = raw.trim();
            let next = (!trimmed.is_empty()).then(|| trimmed.to_owned());
            if next != page.settings.commit_email {
                page.change(|s| s.commit_email = next, cx);
                page.save_personal_cloud(cx);
            }
        }));
        self.email = Some(input.clone());
        input
    }

    fn conflict_age_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        if let Some(input) = &self.conflict_age {
            return input.clone();
        }
        let current = self.settings.merge_conflict_max_thread_age_days.to_string();
        let input = cx.new(|cx| {
            let mut input = TextInput::new("3", window, cx);
            input.set_value(current, cx);
            input
        });
        self._conflict_age = Some(cx.observe(&input, |page, input, cx| {
            let raw = input.read(cx).value(cx);
            let trimmed = raw.trim();
            let parsed = if trimmed.is_empty() {
                None
            } else {
                trimmed
                    .parse::<u32>()
                    .ok()
                    .map(|d| d.min(MAX_MERGE_CONFLICT_THREAD_AGE_DAYS))
            };
            let effective = parsed.unwrap_or(DEFAULT_MERGE_CONFLICT_MAX_THREAD_AGE_DAYS);
            if effective != page.settings.merge_conflict_max_thread_age_days {
                page.update_personal_override(
                    |o, s| {
                        o.merge_conflict_max_thread_age_days = parsed;
                        s.merge_conflict_max_thread_age_days = effective;
                    },
                    cx,
                );
            }
        }));
        self.conflict_age = Some(input.clone());
        input
    }

    fn org_conflict_age_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        if let Some(input) = &self.org_conflict_age {
            return input.clone();
        }
        let current = self
            .cloud
            .as_ref()
            .and_then(|c| c.org_defaults.as_ref())
            .map(|o| o.merge_conflict_max_thread_age_days)
            .unwrap_or(DEFAULT_MERGE_CONFLICT_MAX_THREAD_AGE_DAYS)
            .to_string();
        let input = cx.new(|cx| {
            let mut input = TextInput::new("3", window, cx);
            input.set_value(current, cx);
            input
        });
        self._org_conflict_age = Some(cx.observe(&input, |page, input, cx| {
            let Some(cloud) = &page.cloud else { return };
            if !cloud.can_edit_org {
                return;
            }
            let raw = input.read(cx).value(cx);
            if let Ok(days) = raw.trim().parse::<u32>() {
                let days = days.min(MAX_MERGE_CONFLICT_THREAD_AGE_DAYS);
                let mut org = cloud.org_defaults.clone().unwrap_or_default();
                if org.merge_conflict_max_thread_age_days != days {
                    org.merge_conflict_max_thread_age_days = days;
                    page.save_org_cloud(org, cx);
                }
            }
        }));
        self.org_conflict_age = Some(input.clone());
        input
    }

    fn bot_name_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<TextInput> {
        if let Some(input) = &self.bot_input {
            return input.clone();
        }
        let input = cx.new(|cx| TextInput::new("e.g. coderabbitai[bot]", window, cx));
        self.bot_input = Some(input.clone());
        input
    }

    fn on_scroll_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.set_list_hovered(*hovered) {
            cx.notify();
        }
    }

    fn render_bot_list(
        &mut self,
        theme: &Theme,
        bots: &[ReviewBotEntry],
        for_org: bool,
        editable: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let input = self.bot_name_input(window, cx);
        let mut card = widgets::section_card(theme).mt_0();
        let header = widgets::card_row(theme, true)
            .child(
                div()
                    .flex_1()
                    .text_size(crate::typography::text_xs())
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text_muted)
                    .child("Bot"),
            )
            .child(
                div()
                    .w(px(96.))
                    .text_size(crate::typography::text_xs())
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text_muted)
                    .child("Seen"),
            )
            .when(editable, |el| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .w(px(164.))
                                .h(px(26.))
                                .px(px(8.))
                                .flex()
                                .items_center()
                                .rounded(px(7.))
                                .border_1()
                                .border_color(theme.border)
                                .bg(widgets::select_fill(theme, false))
                                .text_size(crate::typography::text_xs())
                                .child(input),
                        )
                        .child(
                            widgets::text_action(theme, widgets::ActionTone::Quiet, "+ Add")
                                .id(if for_org {
                                    "pr-org-bot-add"
                                } else {
                                    "pr-you-bot-add"
                                })
                                .on_click(cx.listener(move |page, _, _, cx| {
                                    page.add_review_bot(for_org, cx);
                                })),
                        ),
                )
            });
        card = card.child(header);
        if bots.is_empty() {
            card = card.child(
                widgets::card_row(theme, false).child(
                    div()
                        .text_size(crate::typography::ui_rems(13.))
                        .text_color(theme.text_muted)
                        .child("No review bots"),
                ),
            );
        } else {
            for (ix, entry) in bots.iter().enumerate() {
                let login = entry.login.clone();
                let remove_login = login.clone();
                let seen = format_seen(entry.seen_at);
                card = card.child(
                    widgets::card_row(theme, false)
                        .child(
                            div()
                                .flex_1()
                                .font_family(theme.font_mono.clone())
                                .text_size(crate::typography::ui_rems(12.5))
                                .text_color(theme.text_strong)
                                .child(login),
                        )
                        .child(
                            div()
                                .w(px(96.))
                                .text_size(crate::typography::text_xs())
                                .text_color(theme.text_muted)
                                .child(seen),
                        )
                        .when(editable, |el| {
                            el.child(
                                widgets::text_action(theme, widgets::ActionTone::Quiet, "Remove")
                                    .id(("pr-bot-remove", ix))
                                    .on_click(cx.listener(move |page, _, _, cx| {
                                        page.remove_review_bot(for_org, &remove_login, cx);
                                    })),
                            )
                        }),
                );
            }
        }
        widgets::group(
            theme,
            "Bot list",
            "Only these GitHub bots can leave feedback Zuse acts on",
        )
        .child(card)
        .into_any_element()
    }
}

impl popover::ScrollRailHost for PullRequestsPage {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        self.scroll.rail_bar()
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.scroll.rail_scroll()
    }
}

/// Title plus muted description, the left side of every row.
fn copy(theme: &Theme, title: &str, description: impl Into<SharedString>) -> gpui::Div {
    let description: SharedString = description.into();
    div()
        .flex_1()
        .min_w(px(160.0))
        .flex()
        .flex_col()
        .child(widgets::row_title(theme, title.to_owned()))
        .when(!description.is_empty(), |el| {
            el.child(widgets::meta_line(
                theme,
                vec![div().child(description).into_any_element()],
            ))
        })
}

fn input_shell(theme: &Theme, width: f32, child: impl IntoElement) -> gpui::Div {
    div()
        .w(px(width))
        .h(px(28.))
        .px(px(10.))
        .flex()
        .items_center()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.border)
        .bg(widgets::select_fill(theme, false))
        .text_size(crate::typography::ui_rems(13.))
        .child(child)
}

impl Render for PullRequestsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).for_settings_surface();
        let accent = theme.accent;
        let s = self.settings.clone();
        let in_org = self.cloud.as_ref().is_some_and(|c| c.in_org);
        let can_edit_org = self.cloud.as_ref().is_some_and(|c| c.can_edit_org);
        let org_defaults = self
            .cloud
            .as_ref()
            .and_then(|c| c.org_defaults.clone())
            .unwrap_or_default();
        let overrides = self
            .cloud
            .as_ref()
            .map(|c| c.personal_overrides.clone())
            .unwrap_or_default();
        if !in_org && self.tab == ScopeTab::Org {
            self.tab = ScopeTab::You;
        }

        let row = |first: bool, left: gpui::Div, control: AnyElement, dimmed: bool| {
            widgets::card_row(&theme, first)
                .when(dimmed, |el| el.opacity(0.55))
                .child(left)
                .child(control)
        };

        // You / Org tab bar (shown when in a team organization).
        let scope_tabs = in_org.then(|| {
            let tab_btn = |id: &'static str, label: &'static str, target: ScopeTab| {
                let active = self.tab == target;
                div()
                    .id(id)
                    .cursor_pointer()
                    .px(px(12.))
                    .h(px(28.))
                    .rounded(px(7.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(crate::typography::ui_rems(13.))
                    .font_weight(if active {
                        gpui::FontWeight::MEDIUM
                    } else {
                        gpui::FontWeight::NORMAL
                    })
                    .text_color(if active {
                        theme.text_strong
                    } else {
                        theme.text_muted
                    })
                    .when(active, |el| el.bg(theme.wash(0.08)))
                    .hover(|el| el.text_color(theme.text_strong))
                    .child(label)
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.tab = target;
                        cx.notify();
                    }))
            };
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .mt(px(16.))
                .mb(px(16.))
                .child(tab_btn("pr-scope-you", "You", ScopeTab::You))
                .child(tab_btn("pr-scope-org", "Org", ScopeTab::Org))
        });

        let cloud_error = self
            .cloud_error
            .as_ref()
            .map(|err| widgets::error_strip(&theme, err.clone()));

        let body_stack = if self.tab == ScopeTab::Org && in_org {
            // === ORG TAB ===
            let org_open_as = widgets::select(
                "pr-org-open-as",
                "Open pull requests as",
                &theme,
                |p: &mut Self| &mut p.open_as_select,
            )
            .options(
                [
                    widgets::SelectOption::new("Ready for review"),
                    widgets::SelectOption::new("Draft"),
                ],
                (org_defaults.open_as == PullRequestOpenAs::Draft) as usize,
            )
            .width(184.)
            .on_select(move |page, ix, _, cx| {
                if !can_edit_org {
                    return;
                }
                let mut next = page
                    .cloud
                    .as_ref()
                    .and_then(|c| c.org_defaults.clone())
                    .unwrap_or_default();
                next.open_as = if ix == 1 {
                    PullRequestOpenAs::Draft
                } else {
                    PullRequestOpenAs::Ready
                };
                page.save_org_cloud(next, cx);
            })
            .render(&self.open_as_select, cx);

            let org_open_btn = widgets::select(
                "pr-org-open-in-zuse",
                "Open in Zuse button",
                &theme,
                |p: &mut Self| &mut p.open_in_zuse_select,
            )
            .options(
                [
                    widgets::SelectOption::new("Shown"),
                    widgets::SelectOption::new("Hidden"),
                ],
                (!org_defaults.open_in_zuse_button) as usize,
            )
            .width(184.)
            .on_select(move |page, ix, _, cx| {
                if !can_edit_org {
                    return;
                }
                let mut next = page
                    .cloud
                    .as_ref()
                    .and_then(|c| c.org_defaults.clone())
                    .unwrap_or_default();
                next.open_in_zuse_button = ix == 0;
                page.save_org_cloud(next, cx);
            })
            .render(&self.open_in_zuse_select, cx);

            let org_human = widgets::select(
                "pr-org-human-feedback",
                "Human feedback",
                &theme,
                |p: &mut Self| &mut p.human_feedback_select,
            )
            .options(
                ACTION_CHOICES.map(|a| widgets::SelectOption::new(action_label(a))),
                ACTION_CHOICES
                    .iter()
                    .position(|a| *a == org_defaults.human_feedback)
                    .unwrap_or(0),
            )
            .width(184.)
            .on_select(move |page, ix, _, cx| {
                if !can_edit_org {
                    return;
                }
                let mut next = page
                    .cloud
                    .as_ref()
                    .and_then(|c| c.org_defaults.clone())
                    .unwrap_or_default();
                next.human_feedback = ACTION_CHOICES[ix];
                page.save_org_cloud(next, cx);
            })
            .render(&self.human_feedback_select, cx);

            let org_ci =
                widgets::select("pr-org-ci-results", "CI results", &theme, |p: &mut Self| {
                    &mut p.ci_results_select
                })
                .options(
                    ACTION_CHOICES.map(|a| widgets::SelectOption::new(action_label(a))),
                    ACTION_CHOICES
                        .iter()
                        .position(|a| *a == org_defaults.ci_results)
                        .unwrap_or(0),
                )
                .width(184.)
                .on_select(move |page, ix, _, cx| {
                    if !can_edit_org {
                        return;
                    }
                    let mut next = page
                        .cloud
                        .as_ref()
                        .and_then(|c| c.org_defaults.clone())
                        .unwrap_or_default();
                    next.ci_results = ACTION_CHOICES[ix];
                    page.save_org_cloud(next, cx);
                })
                .render(&self.ci_results_select, cx);

            let org_conflict = widgets::select(
                "pr-org-conflict-response",
                "Conflict response",
                &theme,
                |p: &mut Self| &mut p.conflict_response_select,
            )
            .options(
                ACTION_CHOICES.map(|a| widgets::SelectOption::new(action_label(a))),
                ACTION_CHOICES
                    .iter()
                    .position(|a| *a == org_defaults.conflict_response)
                    .unwrap_or(0),
            )
            .width(184.)
            .on_select(move |page, ix, _, cx| {
                if !can_edit_org {
                    return;
                }
                let mut next = page
                    .cloud
                    .as_ref()
                    .and_then(|c| c.org_defaults.clone())
                    .unwrap_or_default();
                next.conflict_response = ACTION_CHOICES[ix];
                page.save_org_cloud(next, cx);
            })
            .render(&self.conflict_response_select, cx);

            let org_age_input = self.org_conflict_age_input(window, cx);
            let org_age_field = div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(input_shell(&theme, 64., org_age_input))
                .child(
                    div()
                        .text_size(crate::typography::text_xs())
                        .text_color(theme.text_muted)
                        .child("days"),
                );

            let org_pr_card = widgets::section_card(&theme)
                .mt_0()
                .child(row(
                    true,
                    copy(
                        &theme,
                        "Open pull requests as",
                        "How chats open new pull requests",
                    ),
                    org_open_as.into_any_element(),
                    !can_edit_org,
                ))
                .child(row(
                    false,
                    copy(
                        &theme,
                        "Open in Zuse button",
                        "Pull requests from cloud chats link back to the chat",
                    ),
                    org_open_btn.into_any_element(),
                    !can_edit_org,
                ))
                .child(row(
                    false,
                    copy(
                        &theme,
                        "Human feedback",
                        "Reviews and comments from people who can write to the repository",
                    ),
                    org_human.into_any_element(),
                    !can_edit_org,
                ))
                .child(row(
                    false,
                    copy(
                        &theme,
                        "CI results",
                        "When checks fail or settle on a pull request Zuse opened",
                    ),
                    org_ci.into_any_element(),
                    !can_edit_org,
                ))
                .child(row(
                    false,
                    copy(
                        &theme,
                        "Conflict response",
                        "When an open pull request becomes conflicted",
                    ),
                    org_conflict.into_any_element(),
                    !can_edit_org,
                ))
                .child(row(
                    false,
                    copy(
                        &theme,
                        "Merge-conflict max thread age",
                        "Conflict updates wake threads active within this many days",
                    ),
                    org_age_field.into_any_element(),
                    !can_edit_org,
                ));

            let org_bot_feedback = widgets::select(
                "pr-org-review-bot-feedback",
                "Review bot feedback",
                &theme,
                |p: &mut Self| &mut p.review_bot_feedback_select,
            )
            .options(
                ACTION_CHOICES.map(|a| widgets::SelectOption::new(action_label(a))),
                ACTION_CHOICES
                    .iter()
                    .position(|a| *a == org_defaults.review_bot_feedback)
                    .unwrap_or(2),
            )
            .width(184.)
            .on_select(move |page, ix, _, cx| {
                if !can_edit_org {
                    return;
                }
                let mut next = page
                    .cloud
                    .as_ref()
                    .and_then(|c| c.org_defaults.clone())
                    .unwrap_or_default();
                next.review_bot_feedback = ACTION_CHOICES[ix];
                page.save_org_cloud(next, cx);
            })
            .render(&self.review_bot_feedback_select, cx);

            let org_bots_card = widgets::section_card(&theme).mt_0().child(row(
                true,
                copy(
                    &theme,
                    "Review bot feedback",
                    "Reviews and comments from listed bots",
                ),
                org_bot_feedback.into_any_element(),
                !can_edit_org,
            ));

            let bot_list = self.render_bot_list(
                &theme,
                &org_defaults.review_bots,
                true,
                can_edit_org,
                window,
                cx,
            );

            widgets::section_stack()
                .child(
                    widgets::group(
                        &theme,
                        "Pull requests",
                        "Organization default for all members; personal overrides win",
                    )
                    .child(org_pr_card),
                )
                .child(widgets::section(&theme, "Review bots", org_bots_card))
                .child(bot_list)
        } else {
            // === YOU TAB ===
            // A switch inside its 56×40 target, the Notifications page's control.
            let switch = |id: &'static str,
                          label: &'static str,
                          on: bool,
                          enabled: bool,
                          flag: Flag,
                          cx: &mut Context<Self>| {
                div()
                    .id(id)
                    .flex_none()
                    .w(px(widgets::SWITCH_WIDTH))
                    .h(px(40.0))
                    .my(px(-6.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .role(gpui::Role::Switch)
                    .aria_label(label)
                    .aria_toggled(if on {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                    .child(widgets::toggle_switch(&theme, on, id))
                    .when(enabled, |el| {
                        el.tab_index(0)
                            .focus_visible(move |style| style.border_2().border_color(accent))
                            .cursor_pointer()
                            .on_click(cx.listener(move |page, _, _, cx| page.toggle(flag, cx)))
                            .on_key_down(|event: &gpui::KeyDownEvent, _, cx| {
                                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                    cx.stop_propagation();
                                }
                            })
                    })
                    .into_any_element()
            };

            // Git section
            let commit_author = widgets::select(
                "pr-commit-author",
                "Commit author",
                &theme,
                |p: &mut Self| &mut p.commit_author_select,
            )
            .options(
                CommitAuthorMode::ALL
                    .map(|mode| widgets::SelectOption::new(mode.label()).note(mode.description())),
                CommitAuthorMode::ALL
                    .iter()
                    .position(|m| *m == s.commit_author)
                    .unwrap_or(1),
            )
            .width(204.)
            .menu_width(310.)
            .on_select(|page, ix, _, cx| {
                let mode = CommitAuthorMode::ALL[ix];
                page.change(|s| s.commit_author = mode, cx);
                page.save_personal_cloud(cx);
            })
            .render(&self.commit_author_select, cx);

            let email = self.email_input(window, cx);
            let email_field = input_shell(&theme, 204., email);

            let prefix = self.prefix_input(window, cx);
            let prefix_field = div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(input_shell(&theme, 148., prefix))
                .child(div().text_color(theme.text_muted).child("/"));

            let example = match s.branch_naming {
                BranchNaming::ChatTitle => "fix-login-redirect",
                BranchNaming::RandomWords => "quiet-aspen",
            };
            let naming =
                widgets::select("pr-branch-naming", "Branch name", &theme, |p: &mut Self| {
                    &mut p.naming_select
                })
                .options(
                    [
                        widgets::SelectOption::new("From the chat title"),
                        widgets::SelectOption::new("Random words"),
                    ],
                    (s.branch_naming == BranchNaming::RandomWords) as usize,
                )
                .width(184.)
                .on_select(|page, ix, _, cx| {
                    page.change(
                        |s| {
                            s.branch_naming = if ix == 1 {
                                BranchNaming::RandomWords
                            } else {
                                BranchNaming::ChatTitle
                            }
                        },
                        cx,
                    )
                })
                .render(&self.naming_select, cx);

            let git_card = widgets::section_card(&theme)
                .mt_0()
                .child(row(
                    true,
                    copy(
                        &theme,
                        "Commit author",
                        "Who authors commits and opens pull requests in cloud chats. On your own computers, Git and GitHub use your sign-in there",
                    ),
                    commit_author.into_any_element(),
                    false,
                ))
                .child(row(
                    false,
                    copy(
                        &theme,
                        "Commit email",
                        "A verified email from your GitHub account, defaults to a private address",
                    ),
                    email_field.into_any_element(),
                    false,
                ))
                .child(row(
                    false,
                    copy(&theme, "Branch prefix", "For new branches, in the cloud and on your computers"),
                    prefix_field.into_any_element(),
                    false,
                ))
                .child(row(
                    false,
                    copy(
                        &theme,
                        "Branch name",
                        format!("On your computers, for example {}", s.git_defaults().branch(example)),
                    ),
                    naming.into_any_element(),
                    false,
                ));

            // Pull requests section (supports Org inheritance when in an org)
            let open_as_opts: Vec<widgets::SelectOption> = if in_org {
                vec![
                    widgets::SelectOption::new(format!(
                        "{} (Org)",
                        open_as_label(org_defaults.open_as)
                    )),
                    widgets::SelectOption::new("Ready for review"),
                    widgets::SelectOption::new("Draft"),
                ]
            } else {
                vec![
                    widgets::SelectOption::new("Ready for review"),
                    widgets::SelectOption::new("Draft"),
                ]
            };
            let open_as_ix = if in_org {
                match overrides.open_as {
                    None => 0,
                    Some(PullRequestOpenAs::Ready) => 1,
                    Some(PullRequestOpenAs::Draft) => 2,
                }
            } else {
                (s.open_as == PullRequestOpenAs::Draft) as usize
            };
            let open_as = widgets::select(
                "pr-open-as",
                "Open pull requests as",
                &theme,
                |p: &mut Self| &mut p.open_as_select,
            )
            .options(open_as_opts, open_as_ix)
            .width(196.)
            .on_select(move |page, ix, _, cx| {
                page.update_personal_override(
                    |o, s| {
                        let picked = if in_org {
                            match ix {
                                0 => None,
                                1 => Some(PullRequestOpenAs::Ready),
                                _ => Some(PullRequestOpenAs::Draft),
                            }
                        } else {
                            Some(if ix == 1 {
                                PullRequestOpenAs::Draft
                            } else {
                                PullRequestOpenAs::Ready
                            })
                        };
                        o.open_as = picked;
                        s.open_as = picked.unwrap_or(org_defaults.open_as);
                    },
                    cx,
                );
            })
            .render(&self.open_as_select, cx);

            let open_btn_opts: Vec<widgets::SelectOption> = if in_org {
                vec![
                    widgets::SelectOption::new(format!(
                        "{} (Org)",
                        shown_label(org_defaults.open_in_zuse_button)
                    )),
                    widgets::SelectOption::new("Shown"),
                    widgets::SelectOption::new("Hidden"),
                ]
            } else {
                vec![
                    widgets::SelectOption::new("Shown"),
                    widgets::SelectOption::new("Hidden"),
                ]
            };
            let open_btn_ix = if in_org {
                match overrides.open_in_zuse_button {
                    None => 0,
                    Some(true) => 1,
                    Some(false) => 2,
                }
            } else {
                (!s.open_in_zuse_button) as usize
            };
            let open_in_zuse = widgets::select(
                "pr-open-in-zuse",
                "Open in Zuse button",
                &theme,
                |p: &mut Self| &mut p.open_in_zuse_select,
            )
            .options(open_btn_opts, open_btn_ix)
            .width(196.)
            .on_select(move |page, ix, _, cx| {
                page.update_personal_override(
                    |o, s| {
                        let picked = if in_org {
                            match ix {
                                0 => None,
                                1 => Some(true),
                                _ => Some(false),
                            }
                        } else {
                            Some(ix == 0)
                        };
                        o.open_in_zuse_button = picked;
                        s.open_in_zuse_button = picked.unwrap_or(org_defaults.open_in_zuse_button);
                    },
                    cx,
                );
            })
            .render(&self.open_in_zuse_select, cx);

            let action_opts = |org_val: EventAction| -> Vec<widgets::SelectOption> {
                let mut opts = Vec::new();
                if in_org {
                    opts.push(widgets::SelectOption::new(format!(
                        "{} (Org)",
                        action_label(org_val)
                    )));
                }
                for a in ACTION_CHOICES {
                    opts.push(widgets::SelectOption::new(action_label(a)));
                }
                opts
            };
            let action_ix = |ovr: Option<EventAction>, local: EventAction| -> usize {
                if in_org {
                    match ovr {
                        None => 0,
                        Some(a) => 1 + ACTION_CHOICES.iter().position(|c| *c == a).unwrap_or(0),
                    }
                } else {
                    ACTION_CHOICES.iter().position(|c| *c == local).unwrap_or(0)
                }
            };
            let pick_action = move |ix: usize| -> Option<EventAction> {
                if in_org {
                    if ix == 0 {
                        None
                    } else {
                        Some(ACTION_CHOICES[ix - 1])
                    }
                } else {
                    Some(ACTION_CHOICES[ix])
                }
            };

            let human_feedback = widgets::select(
                "pr-human-feedback",
                "Human feedback",
                &theme,
                |p: &mut Self| &mut p.human_feedback_select,
            )
            .options(
                action_opts(org_defaults.human_feedback),
                action_ix(overrides.human_feedback, s.human_feedback),
            )
            .width(196.)
            .on_select(move |page, ix, _, cx| {
                let picked = pick_action(ix);
                page.update_personal_override(
                    |o, s| {
                        o.human_feedback = picked;
                        s.human_feedback = picked.unwrap_or(org_defaults.human_feedback);
                    },
                    cx,
                );
            })
            .render(&self.human_feedback_select, cx);

            let ci_results =
                widgets::select("pr-ci-results", "CI results", &theme, |p: &mut Self| {
                    &mut p.ci_results_select
                })
                .options(
                    action_opts(org_defaults.ci_results),
                    action_ix(overrides.ci_results, s.ci_results),
                )
                .width(196.)
                .on_select(move |page, ix, _, cx| {
                    let picked = pick_action(ix);
                    page.update_personal_override(
                        |o, s| {
                            o.ci_results = picked;
                            s.ci_results = picked.unwrap_or(org_defaults.ci_results);
                        },
                        cx,
                    );
                })
                .render(&self.ci_results_select, cx);

            let conflict_response = widgets::select(
                "pr-conflict-response",
                "Conflict response",
                &theme,
                |p: &mut Self| &mut p.conflict_response_select,
            )
            .options(
                action_opts(org_defaults.conflict_response),
                action_ix(overrides.conflict_response, s.conflict_response),
            )
            .width(196.)
            .on_select(move |page, ix, _, cx| {
                let picked = pick_action(ix);
                page.update_personal_override(
                    |o, s| {
                        o.conflict_response = picked;
                        s.conflict_response = picked.unwrap_or(org_defaults.conflict_response);
                    },
                    cx,
                );
            })
            .render(&self.conflict_response_select, cx);

            let age_input = self.conflict_age_input(window, cx);
            let age_field = div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(input_shell(&theme, 64., age_input))
                .child(
                    div()
                        .text_size(crate::typography::text_xs())
                        .text_color(theme.text_muted)
                        .child("days"),
                );

            let pr_card = widgets::section_card(&theme)
                .mt_0()
                .child(row(
                    true,
                    copy(
                        &theme,
                        "Open pull requests as",
                        "How chats open new pull requests",
                    ),
                    open_as.into_any_element(),
                    false,
                ))
                .child(row(
                    false,
                    copy(
                        &theme,
                        "Open in Zuse button",
                        "Pull requests from cloud chats link back to the chat",
                    ),
                    open_in_zuse.into_any_element(),
                    false,
                ))
                .child(row(
                    false,
                    copy(
                        &theme,
                        "Human feedback",
                        "Reviews and comments from people who can write to the repository",
                    ),
                    human_feedback.into_any_element(),
                    false,
                ))
                .child(row(
                    false,
                    copy(
                        &theme,
                        "CI results",
                        "When checks fail or settle on a pull request Zuse opened",
                    ),
                    ci_results.into_any_element(),
                    false,
                ))
                .child(row(
                    false,
                    copy(
                        &theme,
                        "Conflict response",
                        "When an open pull request becomes conflicted",
                    ),
                    conflict_response.into_any_element(),
                    false,
                ))
                .child(row(
                    false,
                    copy(
                        &theme,
                        "Merge-conflict max thread age",
                        "Conflict updates wake threads active within this many days",
                    ),
                    age_field.into_any_element(),
                    false,
                ));

            // Review bots section
            let review_bot_feedback = widgets::select(
                "pr-review-bot-feedback",
                "Review bot feedback",
                &theme,
                |p: &mut Self| &mut p.review_bot_feedback_select,
            )
            .options(
                action_opts(org_defaults.review_bot_feedback),
                action_ix(overrides.review_bot_feedback, s.review_bot_feedback),
            )
            .width(196.)
            .on_select(move |page, ix, _, cx| {
                let picked = pick_action(ix);
                page.update_personal_override(
                    |o, s| {
                        o.review_bot_feedback = picked;
                        s.review_bot_feedback = picked.unwrap_or(org_defaults.review_bot_feedback);
                        s.act_on_bot_comments = s.review_bot_feedback != EventAction::Ignore;
                    },
                    cx,
                );
            })
            .render(&self.review_bot_feedback_select, cx);

            let review_bots_card = widgets::section_card(&theme).mt_0().child(row(
                true,
                copy(
                    &theme,
                    "Review bot feedback",
                    "Reviews and comments from listed bots",
                ),
                review_bot_feedback.into_any_element(),
                false,
            ));

            let personal_bot_list = (!in_org)
                .then(|| self.render_bot_list(&theme, &s.review_bots, false, true, window, cx));

            // Local Auto-fix (shared with Settings → General)
            use zuse_protocol::pr_watch::PrAutoFixScope as Scope;
            let scope = super::current(cx).pr_auto_fix;
            let auto_fix = widgets::select("pr-auto-fix", "Auto-fix", &theme, |p: &mut Self| {
                &mut p.auto_fix_select
            })
            .options(
                Scope::ALL.map(|choice| widgets::SelectOption::new(choice.label())),
                Scope::ALL.iter().position(|c| *c == scope).unwrap_or(0),
            )
            .width(184.)
            .on_select(|_, ix, _, cx| {
                let choice = Scope::ALL[ix];
                super::update(super::SavePolicy::Immediate, cx, |settings| {
                    settings.pr_auto_fix = choice
                });
                cx.refresh_windows();
            })
            .render(&self.auto_fix_select, cx);
            let auto_fix_on = scope != Scope::Off;
            let follow_up = widgets::section_card(&theme)
                .mt_0()
                .child(row(
                    true,
                    copy(
                        &theme,
                        "Auto-fix",
                        "Sends the chat back to fix failing checks, review comments and merge conflicts",
                    ),
                    auto_fix.into_any_element(),
                    false,
                ))
                .child(row(
                    false,
                    copy(
                        &theme,
                        "Include review bots",
                        "Act on reviews from the bots on your list too",
                    ),
                    switch(
                        "pr-bot-comments",
                        "Include review bots",
                        s.act_on_bot_comments,
                        auto_fix_on,
                        Flag::BotComments,
                        cx,
                    ),
                    !auto_fix_on,
                ));

            // Zuse Review — only where the reviewer runs.
            let review = (self.reviewer == Reviewer::Available).then(|| {
                let choices = self.account_choices();
                let picked = choices
                    .iter()
                    .position(|(backend, id, _)| {
                        *backend == s.review_backend && *id == s.review_account_id
                    })
                    .or_else(|| choices.iter().position(|(b, _, _)| *b == s.review_backend))
                    .unwrap_or(0);
                let account = widgets::select(
                    "pr-review-account",
                    "Review with",
                    &theme,
                    |p: &mut Self| &mut p.account_select,
                )
                .options(
                    choices.iter().map(|(backend, _, who)| {
                        widgets::SelectOption::new(format!("{} · {who}", backend_name(*backend)))
                    }),
                    picked,
                )
                .width(240.)
                .menu_width(280.)
                .on_select(move |page, ix, _, cx| {
                    let Some((backend, id, _)) = page.account_choices().get(ix).cloned() else {
                        return;
                    };
                    let switched = backend != page.settings.review_backend;
                    page.change(
                        |s| {
                            s.review_backend = backend;
                            s.review_account_id = id;
                            if switched {
                                s.review_model = None;
                            }
                        },
                        cx,
                    );
                    page.load_models(cx);
                })
                .render(&self.account_select, cx);
                let models: Vec<(Option<String>, String)> =
                    std::iter::once((None, "Account default".to_owned()))
                        .chain(
                            self.models
                                .iter()
                                .map(|m| (Some(m.id.clone()), m.label.clone())),
                        )
                        .collect();
                let model_ix = models
                    .iter()
                    .position(|(id, _)| *id == s.review_model)
                    .unwrap_or(0);
                let model =
                    widgets::select("pr-review-model", "Review model", &theme, |p: &mut Self| {
                        &mut p.model_select
                    })
                    .options(
                        models
                            .iter()
                            .map(|(_, label)| widgets::SelectOption::new(label.clone())),
                        model_ix,
                    )
                    .width(240.)
                    .on_select(move |page, ix, _, cx| {
                        let id = if ix == 0 {
                            None
                        } else {
                            page.models.get(ix - 1).map(|m| m.id.clone())
                        };
                        page.change(|s| s.review_model = id, cx);
                    })
                    .render(&self.model_select, cx);
                widgets::section_card(&theme)
                    .mt_0()
                    .child(row(
                        true,
                        copy(
                            &theme,
                            "Review new pull requests",
                            "Starts a review when one of your chats opens a pull request",
                        ),
                        switch(
                            "pr-auto-review",
                            "Review new pull requests",
                            s.auto_review,
                            true,
                            Flag::AutoReview,
                            cx,
                        ),
                        false,
                    ))
                    .child(row(
                        false,
                        copy(
                            &theme,
                            "Review with",
                            "Runs on this plan and counts toward its limits",
                        ),
                        account.into_any_element(),
                        false,
                    ))
                    .child(row(
                        false,
                        copy(&theme, "Model", ""),
                        model.into_any_element(),
                        false,
                    ))
                    .child(row(
                        false,
                        copy(
                            &theme,
                            "Fix what the review finds",
                            "Sends findings back to the chat that opened the pull request",
                        ),
                        switch(
                            "pr-fix-findings",
                            "Fix what the review finds",
                            s.fix_review_findings,
                            true,
                            Flag::FixFindings,
                            cx,
                        ),
                        false,
                    ))
            });

            let github_app_section =
                (self.github_app.enabled || self.github_app.signed_in).then(|| {
                    let mut card = widgets::section_card(&theme).mt_0();
                    if self.github_app.signed_in {
                        card = card.child(row(
                            true,
                            copy(
                                &theme,
                                "Zuse for GitHub",
                                "Dedicated App rate limits · falls back to gh CLI on other repos",
                            ),
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(widgets::badge_active(&theme, "Connected"))
                                .child(
                                    widgets::text_action(
                                        &theme,
                                        widgets::ActionTone::Quiet,
                                        "Sign out",
                                    )
                                    .id("pr-github-app-signout")
                                    .on_click(cx.listener(
                                        |page, _, _, cx| {
                                            page.sign_out_github_app(cx);
                                        },
                                    )),
                                )
                                .into_any_element(),
                            false,
                        ));
                    } else {
                        let busy = self.github_app_busy || self.github_app.pending.is_some();
                        card = card.child(row(
                            true,
                            copy(
                                &theme,
                                "Zuse for GitHub",
                                "Higher rate limits and PR attribution via the GitHub App",
                            ),
                            widgets::text_action(
                                &theme,
                                widgets::ActionTone::Filled,
                                if busy { "Signing in…" } else { "Sign in" },
                            )
                            .id("pr-github-app-signin")
                            .on_click(cx.listener(|page, _, _, cx| {
                                page.start_github_app_sign_in(cx);
                            }))
                            .into_any_element(),
                            false,
                        ));
                    }
                    let error = self
                        .github_app
                        .error
                        .as_ref()
                        .map(|msg| widgets::error_strip(&theme, msg.clone()));
                    widgets::section(&theme, "GitHub", card).children(error)
                });

            let pr_desc = if in_org {
                "Personal overrides for threads you start; Org default inherits the organization setting"
            } else {
                "Defaults for pull requests Zuse opens and tracks"
            };

            widgets::section_stack()
                .children(github_app_section)
                .child(
                    widgets::group(&theme, "Git", "Commit identity and branch names")
                        .child(git_card),
                )
                .child(widgets::group(&theme, "Pull requests", pr_desc).child(pr_card))
                .child(widgets::section(&theme, "Review bots", review_bots_card))
                .children(personal_bot_list)
                .child(
                    widgets::group(
                        &theme,
                        "After a pull request opens",
                        "Local desktop auto-fix for checks, comments and conflicts",
                    )
                    .child(follow_up),
                )
                .children(review.map(|card| {
                    widgets::group(
                        &theme,
                        "Zuse Review",
                        "Reviews on this computer with your own plan, and posts as the Zuse GitHub app",
                    )
                    .child(card)
                }))
        };

        let device_dialog = self.github_app.pending.as_ref().map(|pending| {
            let code = pending.user_code.clone();
            let code_for_open = code.clone();
            let uri = pending.verification_uri.clone();
            let copied = self.github_app_copied;
            let code_field = popover::dialog_field(
                div()
                    .id("pr-github-app-code")
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .cursor_pointer()
                    .on_click(cx.listener(move |page, _, _, cx| {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(code.clone()));
                        page.github_app_copied = true;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .font_family(theme.font_mono.clone())
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text_strong)
                            .child(pending.user_code.clone()),
                    )
                    .child(
                        div()
                            .text_size(crate::typography::text_xs())
                            .text_color(if copied {
                                theme.accent
                            } else {
                                theme.text_muted
                            })
                            .child(if copied { "Copied" } else { "Copy" }),
                    )
                    .into_any_element(),
            )
            .mt(px(14.0));
            let card = popover::dialog_card(&theme)
                .child(popover::dialog_title(&theme, "Sign in with Zuse for GitHub"))
                .child(
                    popover::dialog_body(
                        &theme,
                        "Copy this code and approve Zuse in your browser. This closes automatically once approved.",
                    )
                    .mt(px(6.0)),
                )
                .child(code_field)
                .child(
                    div()
                        .mt(px(10.0))
                        .text_size(crate::typography::text_xs())
                        .text_color(theme.text_muted)
                        .child("Waiting for approval…"),
                )
                .child(
                    popover::dialog_footer(&theme)
                        .child(
                            popover::btn_ghost(&theme, "Cancel", "pr-github-app-cancel")
                                .id("pr-github-app-cancel")
                                .on_click(cx.listener(|page, _, _, cx| {
                                    page.cancel_github_app_sign_in(cx);
                                })),
                        )
                        .child(
                            popover::btn_primary(&theme, "Open GitHub")
                                .id("pr-github-app-open")
                                .on_click(cx.listener(move |page, _, _, cx| {
                                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                        code_for_open.clone(),
                                    ));
                                    page.github_app_copied = true;
                                    cx.open_url(&uri);
                                    cx.notify();
                                })),
                        ),
                );
            popover::modal(
                "pr-github-app-device-modal",
                window.viewport_size(),
                card.into_any_element(),
            )
        });

        let scrollbar = popover::rail(self, "pull-requests-page-scrollbar", &theme, cx);
        div()
            .id("pull-requests-page-host")
            .relative()
            .size_full()
            .on_hover(cx.listener(Self::on_scroll_hovered))
            .child(
                crate::edge_fade::edge_faded(
                    16.0,
                    true,
                    true,
                    div()
                        .id("pull-requests-page")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll.scroll)
                        .child(
                            widgets::settings_page_column(window)
                                .child(widgets::section_title(
                                    &theme,
                                    "Git & pull requests",
                                    "How Zuse commits and handles pull requests",
                                ))
                                .children(scope_tabs)
                                .children(cloud_error)
                                .child(body_stack),
                        ),
                )
                .fade_overflow_y(&self.scroll.scroll),
            )
            .children(scrollbar)
            .children(device_dialog)
    }
}
