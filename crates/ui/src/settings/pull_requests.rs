//! Settings → Pull requests: how chats name branches and open pull requests,
//! what Zuse does once one is open, and Zuse Review. The Zuse Review frame
//! only appears on a computer whose reviewer can actually run, or where it is
//! still on. The engine keeps its settings, so the web client shows the same.

use gpui::{
    AnyElement, Context, Entity, EventEmitter, SharedString, Subscription, Task, Window, div,
    prelude::*, px,
};
use serde_json::json;
use zuse_protocol::code_review::ReviewBackend;
use zuse_protocol::pull_request_settings::{
    BranchNaming, PullRequestOpenAs, PullRequestSettings, RepositoryReviewSettings, ReviewSettings,
    ReviewSettingsChange, ReviewSettingsView, ReviewerChoice, normalize_prefix,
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

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Flag {
    BotComments,
    AutoReview,
    FixFindings,
}

/// A repository's own choice in the order its select lists them.
const REPOSITORY_CHOICES: [Option<bool>; 3] = [None, Some(true), Some(false)];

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
    naming_select: widgets::SelectState,
    open_as_select: widgets::SelectState,
    auto_fix_select: widgets::SelectState,
    account_select: widgets::SelectState,
    model_select: widgets::SelectState,
    /// The engine's review settings; `None` until loaded or on an older engine.
    review: Option<ReviewSettingsView>,
    review_error: Option<String>,
    reviewer_message: Option<String>,
    review_save: Option<Task<()>>,
    repository_selects: std::collections::HashMap<(String, Flag), widgets::SelectState>,
    /// Repositories picked here. They stay listed while the page is open,
    /// even back on the defaults.
    added_repositories: Vec<String>,
    add_repository_select: widgets::SelectState,
    load: Option<Task<()>>,
    model_load: Option<Task<()>>,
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

fn repository_entry<'a>(
    settings: &'a ReviewSettings,
    repository: &str,
) -> Option<&'a RepositoryReviewSettings> {
    settings
        .repositories
        .iter()
        .find(|r| r.repository.eq_ignore_ascii_case(repository))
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
            naming_select: Default::default(),
            open_as_select: Default::default(),
            auto_fix_select: Default::default(),
            account_select: Default::default(),
            model_select: Default::default(),
            review: None,
            review_error: None,
            reviewer_message: None,
            review_save: None,
            repository_selects: Default::default(),
            added_repositories: Vec::new(),
            add_repository_select: Default::default(),
            load: None,
            model_load: None,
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
            (|p: &mut Self| &mut p.naming_select) as fn(&mut Self) -> &mut widgets::SelectState,
            |p: &mut Self| &mut p.open_as_select,
            |p: &mut Self| &mut p.auto_fix_select,
            |p: &mut Self| &mut p.account_select,
            |p: &mut Self| &mut p.model_select,
            |p: &mut Self| &mut p.add_repository_select,
        ] {
            if reach(self).is_open() {
                widgets::close_select(self, reach, cx);
                return true;
            }
        }
        let open = self
            .repository_selects
            .iter()
            .find(|(_, select)| select.is_open())
            .map(|(key, _)| key.clone());
        if let Some(key) = open {
            widgets::close_select(
                self,
                move |p: &mut Self| p.repository_selects.entry(key.clone()).or_default(),
                cx,
            );
            return true;
        }
        false
    }

    fn change(&mut self, edit: impl FnOnce(&mut PullRequestSettings), cx: &mut Context<Self>) {
        edit(&mut self.settings);
        cx.emit(PullRequestsEvent::Changed(self.settings.clone()));
        cx.notify();
    }

    fn toggle(&mut self, flag: Flag, cx: &mut Context<Self>) {
        let on = |f: fn(&ReviewSettings) -> bool| self.review.as_ref().map(|v| !f(&v.settings));
        match flag {
            Flag::BotComments => {
                self.change(|s| s.act_on_bot_comments = !s.act_on_bot_comments, cx);
            }
            Flag::AutoReview => {
                let auto_review = on(|s| s.auto_review);
                self.change_review(
                    ReviewSettingsChange {
                        auto_review,
                        ..Default::default()
                    },
                    cx,
                );
            }
            Flag::FixFindings => {
                let fix_review_findings = on(|s| s.fix_review_findings);
                self.change_review(
                    ReviewSettingsChange {
                        fix_review_findings,
                        ..Default::default()
                    },
                    cx,
                );
            }
        }
    }

    /// Show the change at once; the engine's answer is what stays.
    fn change_review(&mut self, change: ReviewSettingsChange, cx: &mut Context<Self>) {
        let (Some(engine), Some(view)) =
            (self.state.read(cx).engine().cloned(), self.review.as_mut())
        else {
            return;
        };
        let before = view.clone();
        view.settings.apply(change.clone());
        self.load_models(cx);
        cx.notify();
        // One change at a time, so answers can't arrive out of order.
        let previous = self.review_save.take();
        self.review_save = Some(cx.spawn(async move |this, cx| {
            if let Some(previous) = previous {
                previous.await;
            }
            let result = engine
                .client()
                .call(
                    methods::SET_REVIEW_SETTINGS,
                    serde_json::to_value(change).unwrap_or_default(),
                )
                .await;
            let _ = this.update(cx, |page, cx| {
                match result.map(serde_json::from_value::<ReviewSettingsView>) {
                    Ok(Ok(view)) => {
                        page.review = Some(view);
                        page.review_error = None;
                    }
                    Ok(Err(_)) => {}
                    Err(error) => {
                        page.review = Some(before);
                        page.review_error =
                            Some(format!("Couldn't save the review settings: {error}"));
                    }
                }
                cx.notify();
            });
        }));
    }

    fn add_repository(&mut self, repository: String) {
        if !self.added_repositories.contains(&repository) {
            self.added_repositories.push(repository);
        }
    }

    /// Repositories with a row of their own, and the ones that can get one.
    fn repositories(&self, view: &ReviewSettingsView) -> (Vec<String>, Vec<String>) {
        let own = view.settings.repositories.iter().map(|r| &r.repository);
        let mut listed: Vec<String> = own.chain(&self.added_repositories).cloned().collect();
        listed.sort_by_key(|r| r.to_ascii_lowercase());
        listed.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        let mut others = view.known_repositories.clone();
        others.retain(|r| !listed.iter().any(|l| l.eq_ignore_ascii_case(r)));
        (listed, others)
    }

    fn choose_for_repository(
        &mut self,
        repository: &str,
        flag: Flag,
        choice: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        self.add_repository(repository.to_owned());
        let Some(view) = &self.review else { return };
        let mut entry = repository_entry(&view.settings, repository)
            .cloned()
            .unwrap_or_default();
        entry.repository = repository.to_owned();
        match flag {
            Flag::FixFindings => entry.fix_review_findings = choice,
            _ => entry.auto_review = choice,
        }
        self.change_review(
            ReviewSettingsChange {
                repository: Some(entry),
                ..Default::default()
            },
            cx,
        );
    }

    /// Reviewer availability and the accounts a review may run on.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        self.load = Some(cx.spawn(async move |this, cx| {
            let setup = engine
                .client()
                .call(methods::GET_CODE_REVIEW_SETUP, json!({}))
                .await;
            let review = engine
                .client()
                .call(methods::GET_REVIEW_SETTINGS, json!({}))
                .await
                .ok()
                .and_then(|value| serde_json::from_value::<ReviewSettingsView>(value).ok());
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
                .and_then(|value| {
                    serde_json::from_value::<Vec<AgentAccount>>(value["accounts"].clone()).ok()
                })
                .unwrap_or_default();
            let _ = this.update(cx, |page, cx| {
                page.reviewer_message = setup
                    .as_ref()
                    .ok()
                    .and_then(|value| value["message"].as_str())
                    .map(str::to_owned);
                page.review = review;
                page.reviewer = match setup {
                    Ok(value) if value["installed"] == true => Reviewer::Available,
                    _ => Reviewer::Unavailable,
                };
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
        let Some(backend) = self.review.as_ref().map(|v| v.settings.review_backend) else {
            return;
        };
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
            let mut input = TextInput::new("No prefix", window, cx);
            input.set_value(current, cx);
            input
        });
        self._prefix = Some(cx.observe(&input, |page, input, cx| {
            let next = normalize_prefix(&input.read(cx).value(cx));
            if next != page.settings.branch_prefix {
                page.change(|s| s.branch_prefix = next, cx);
            }
        }));
        self.prefix = Some(input.clone());
        input
    }

    fn on_scroll_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.set_list_hovered(*hovered) {
            cx.notify();
        }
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

impl Render for PullRequestsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).for_settings_surface();
        let accent = theme.accent;
        let s = self.settings.clone();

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
        let row = |first: bool, left: gpui::Div, control: AnyElement, dimmed: bool| {
            widgets::card_row(&theme, first)
                .when(dimmed, |el| el.opacity(0.55))
                .child(left)
                .child(control)
        };

        // Branches
        let prefix = self.prefix_input(window, cx);
        let prefix_field = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .w(px(148.))
                    .h(px(28.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(widgets::select_fill(&theme, false))
                    .text_size(crate::typography::ui_rems(13.))
                    .child(prefix),
            )
            .child(div().text_color(theme.text_muted).child("/"));
        let example = match s.branch_naming {
            BranchNaming::ChatTitle => "fix-login-redirect",
            BranchNaming::RandomWords => "quiet-aspen",
        };
        let naming = widgets::select("pr-branch-naming", "Branch name", &theme, |p: &mut Self| {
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
        let branches = widgets::section_card(&theme)
            .mt_0()
            .child(row(
                true,
                copy(
                    &theme,
                    "Branch prefix",
                    "Comes before every branch a chat creates",
                ),
                prefix_field.into_any_element(),
                false,
            ))
            .child(row(
                false,
                copy(
                    &theme,
                    "Branch name",
                    format!("For example {}", s.branch(example)),
                ),
                naming.into_any_element(),
                false,
            ));

        // Opening
        let open_as = widgets::select(
            "pr-open-as",
            "Open pull requests as",
            &theme,
            |p: &mut Self| &mut p.open_as_select,
        )
        .options(
            [
                widgets::SelectOption::new("Ready for review"),
                widgets::SelectOption::new("Draft"),
            ],
            (s.open_as == PullRequestOpenAs::Draft) as usize,
        )
        .width(184.)
        .on_select(|page, ix, _, cx| {
            page.change(
                |s| {
                    s.open_as = if ix == 1 {
                        PullRequestOpenAs::Draft
                    } else {
                        PullRequestOpenAs::Ready
                    }
                },
                cx,
            )
        })
        .render(&self.open_as_select, cx);
        let opening = widgets::section_card(&theme).mt_0().child(row(
            true,
            copy(
                &theme,
                "Open pull requests as",
                "Drafts stay out of reviewers' queues until you mark them ready",
            ),
            open_as.into_any_element(),
            false,
        ));

        // Follow-up: the same host-pushed auto-fix scope as Settings → General.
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
                    "Act on comments from review bots too",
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

        // Zuse Review: where the reviewer runs, or to turn it off where it no longer does.
        let view = self.review.clone().filter(|v| {
            let s = &v.settings;
            match self.reviewer {
                Reviewer::Available => true,
                Reviewer::Unavailable => {
                    s.auto_review || s.fix_review_findings || !s.repositories.is_empty()
                }
                Reviewer::Unknown => false,
            }
        });
        let review = view.as_ref().map(|view| {
            let s = &view.settings;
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
                let Some(current) = page.review.as_ref().map(|v| v.settings.clone()) else {
                    return;
                };
                page.change_review(
                    ReviewSettingsChange {
                        reviewer: Some(ReviewerChoice {
                            backend,
                            account_id: id,
                            model: current
                                .review_model
                                .filter(|_| backend == current.review_backend),
                        }),
                        ..Default::default()
                    },
                    cx,
                );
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
                    let Some(current) = page.review.as_ref().map(|v| v.settings.clone()) else {
                        return;
                    };
                    page.change_review(
                        ReviewSettingsChange {
                            reviewer: Some(ReviewerChoice {
                                backend: current.review_backend,
                                account_id: current.review_account_id,
                                model: id,
                            }),
                            ..Default::default()
                        },
                        cx,
                    );
                })
                .render(&self.model_select, cx);
            widgets::section_card(&theme)
                .mt_0()
                .child(row(
                    true,
                    copy(
                        &theme,
                        "Review new pull requests",
                        "Starts a review when one of your chats opens a pull request, and again after each push",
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
                        "Sends findings back to the chat that opened the pull request, up to 3 times",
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

        let (listed, others) = view
            .as_ref()
            .map(|v| self.repositories(v))
            .unwrap_or_default();
        for repository in &listed {
            for flag in [Flag::AutoReview, Flag::FixFindings] {
                self.repository_selects
                    .entry((repository.clone(), flag))
                    .or_default();
            }
        }
        let any = !listed.is_empty() || !others.is_empty();
        let repositories = view.as_ref().filter(|_| any).map(|view| {
            let mut card = widgets::section_card(&theme).mt_0();
            for (ix, repository) in listed.iter().enumerate() {
                let entry = repository_entry(&view.settings, repository);
                let mut choose = |flag: Flag, label: &str, options: [&'static str; 3]| {
                    let current = entry.and_then(|r| match flag {
                        Flag::FixFindings => r.fix_review_findings,
                        _ => r.auto_review,
                    });
                    let key = (repository.clone(), flag);
                    let reach = key.clone();
                    let target = repository.clone();
                    widgets::select(
                        format!("pr-repository-{ix}-{}", (flag == Flag::FixFindings) as u8),
                        format!("{label} {repository}"),
                        &theme,
                        move |p: &mut Self| p.repository_selects.entry(reach.clone()).or_default(),
                    )
                    .options(
                        options.map(widgets::SelectOption::new),
                        REPOSITORY_CHOICES
                            .iter()
                            .position(|c| *c == current)
                            .unwrap_or(0),
                    )
                    .width(148.)
                    .on_select(move |page, ix, _, cx| {
                        page.choose_for_repository(&target, flag, REPOSITORY_CHOICES[ix], cx);
                    })
                    .render(&self.repository_selects[&key], cx)
                };
                let review = choose(
                    Flag::AutoReview,
                    "Review pull requests in",
                    ["Reviews: default", "Reviews: always", "Reviews: never"],
                );
                let fix = choose(
                    Flag::FixFindings,
                    "Fix review findings in",
                    ["Fixes: default", "Fixes: always", "Fixes: never"],
                );
                card = card.child(row(
                    ix == 0,
                    copy(&theme, repository, ""),
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(review)
                        .child(fix)
                        .into_any_element(),
                    false,
                ));
            }
            if !others.is_empty() {
                let add = widgets::select(
                    "pr-repository-add",
                    "Add a repository",
                    &theme,
                    |p: &mut Self| &mut p.add_repository_select,
                )
                .options(
                    std::iter::once("Choose a repository".to_owned())
                        .chain(others.iter().cloned())
                        .map(widgets::SelectOption::new),
                    0,
                )
                .width(304.)
                .on_select(move |page, ix, _, cx| {
                    if let Some(repository) = ix.checked_sub(1).and_then(|ix| others.get(ix)) {
                        page.add_repository(repository.clone());
                        cx.notify();
                    }
                })
                .render(&self.add_repository_select, cx);
                card = card.child(row(
                    listed.is_empty(),
                    copy(&theme, "Add a repository", ""),
                    add.into_any_element(),
                    false,
                ));
            }
            widgets::group(
                &theme,
                "Repositories",
                "Override the settings above for one repository",
            )
            .child(card)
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
                                    "Pull requests",
                                    "How chats name branches and open pull requests, and what Zuse does once one is open. Each chat can still change these for itself.",
                                ))
                                .child(
                                    widgets::section_stack()
                                        .children(github_app_section)
                                        .child(widgets::section(&theme, "Branches", branches))
                                        .child(widgets::section(&theme, "Opening pull requests", opening))
                                        .child(
                                            widgets::group(
                                                &theme,
                                                "After a pull request opens",
                                                "Zuse watches checks, comments and conflicts on pull requests your chats open",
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
                                            .children(
                                                (self.reviewer == Reviewer::Unavailable).then(
                                                    || {
                                                        widgets::warning_strip(
                                                            &theme,
                                                            self.reviewer_message
                                                                .clone()
                                                                .unwrap_or_else(|| {
                                                                    "Zuse Review isn't installed on this device yet.".into()
                                                                }),
                                                        )
                                                    },
                                                ),
                                            )
                                            .children(self.review_error.clone().map(|error| {
                                                widgets::error_strip(&theme, error)
                                            }))
                                        }))
                                        .children(repositories),
                                ),
                        ),
                )
                .fade_overflow_y(&self.scroll.scroll),
            )
            .children(scrollbar)
            .children(device_dialog)
    }
}
