//! The sidebar's "Get started" checklist: the next steps after onboarding,
//! each wired to the action that already does it, ticked off from workspace
//! state. Shown per workspace; dismissal and folding persist in settings.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SetupTask {
    LinkGithub,
    BaseComputer,
    Project,
    Chat,
    Intern,
    Invite,
    Plugin,
}

impl SetupTask {
    fn label(self) -> &'static str {
        match self {
            Self::LinkGithub => "Link your GitHub",
            Self::BaseComputer => "Set up base computer",
            Self::Project => "Add a project",
            Self::Chat => "Start your first chat",
            Self::Intern => "Create an Intern",
            Self::Invite => "Invite a teammate",
            Self::Plugin => "Connect a plugin",
        }
    }

    fn detail(self) -> &'static str {
        match self {
            Self::LinkGithub => {
                "Your cloud chats push and open pull requests as you. Link your GitHub so they can."
            }
            Self::BaseComputer => {
                "The agent reads your repositories and installs what they need (toolchains, package managers, dependencies), so every cloud chat starts ready."
            }
            Self::Project => "Add a folder on this computer or a repository.",
            Self::Chat => "Ask an agent to fix a bug, explain some code or build something.",
            Self::Intern => "An agent that keeps working on its own and remembers what it learns.",
            Self::Invite => "Share repositories, agents and billing with your team.",
            Self::Plugin => "Connect your agents to the services your projects use.",
        }
    }
}

/// What the checklist reads. `None` hides a task that doesn't apply here
/// (local-only builds, members who can't invite, no Cloud plan).
#[derive(Clone, Copy, Debug, Default)]
struct Signals {
    has_project: bool,
    /// Whether this person's own GitHub is linked, in a workspace whose
    /// repositories are on GitHub.
    github: Option<bool>,
    has_chat: bool,
    base_computer: Option<bool>,
    intern: Option<bool>,
    invite: Option<bool>,
    plugin: Option<bool>,
}

/// The tasks the checklist last drew.
pub(super) type Shown = Vec<(SetupTask, bool)>;

/// Keeps the list steady while its inputs refresh: a task drawn before stays,
/// with its last state, while its signal is briefly unknown. A known signal
/// always wins, so a base computer whose build fails becomes undone again.
fn steady(previous: Option<&Shown>, mut now: Shown) -> Shown {
    let Some(previous) = previous else {
        return now;
    };
    for (task, done) in previous {
        if !now.iter().any(|(t, _)| t == task) {
            now.push((*task, *done));
        }
    }
    now.sort_by_key(|(task, _)| *task as u8);
    now
}

fn tasks(signals: Signals) -> Vec<(SetupTask, bool)> {
    [
        (SetupTask::LinkGithub, signals.github),
        (SetupTask::BaseComputer, signals.base_computer),
        (SetupTask::Project, Some(signals.has_project)),
        (SetupTask::Chat, Some(signals.has_chat)),
        (SetupTask::Intern, signals.intern),
        (SetupTask::Invite, signals.invite),
        (SetupTask::Plugin, signals.plugin),
    ]
    .into_iter()
    .filter_map(|(task, done)| Some((task, done?)))
    .collect()
}

/// A workspace without a recorded choice starts the checklist when it is
/// new and empty, or once it has finished onboarding.
fn enrolls(has_project: bool, onboarded: bool) -> bool {
    !has_project || onboarded
}

/// `enrolled`: `Some(false)` while setting up, `Some(true)` once hidden.
fn visible(enrolled: Option<bool>, enrolls_now: bool, tasks: &[(SetupTask, bool)]) -> bool {
    enrolled.map_or(enrolls_now, |dismissed| !dismissed) && tasks.iter().any(|(_, done)| !done)
}

type CloudKey = (String, String, Option<String>, u64);

pub(super) struct CloudState {
    key: CloudKey,
    /// `None` until the machine settings load, or when this person can't
    /// change them.
    base_computer: Option<bool>,
    /// `None` until read, or when this server has no GitHub.
    github: Option<bool>,
    _watch: Task<()>,
}

/// Whether this person's own GitHub is linked, from a `CLOUD_GITHUB`
/// reply: the catalog names a `user` once linked. `None` for a reply about
/// another account; `Some(None)` when this server has no GitHub.
fn github_linked(
    value: &serde_json::Value,
    account: &str,
    organization: Option<&str>,
) -> Option<Option<bool>> {
    if value["accountId"].as_str() != Some(account)
        || value["organizationId"].as_str() != organization
    {
        return None;
    }
    let data = &value["data"];
    if data["configured"] != true {
        return Some(None);
    }
    Some(Some(data["user"]["login"].is_string()))
}

/// Whether the base computer has been set up: a setup script was saved
/// (by the setup chat or by hand) and its build didn't fail. `None` for a
/// reply about another account; `Some(None)` when this person can't edit it.
fn base_computer_configured(
    value: &serde_json::Value,
    account: &str,
    organization: Option<&str>,
) -> Option<Option<bool>> {
    if value["accountId"].as_str() != Some(account)
        || value["organizationId"].as_str() != organization
    {
        return None;
    }
    let data = &value["data"];
    if data["canEdit"] == false {
        return Some(None);
    }
    let script = data["recipe"]["setupScript"].as_str()?;
    Some(Some(
        !script.trim().is_empty() && data["imageState"].as_str() != Some("failed"),
    ))
}

/// Whether the machine image is still being built: a saved script counts
/// as set up only until that build fails, so keep watching it.
fn base_computer_building(value: &serde_json::Value) -> bool {
    matches!(
        value["data"]["imageState"].as_str(),
        Some("queued" | "building")
    )
}

/// The setup chat onboarding opens, from the sidebar's Cloud projects: on
/// the newest repository, asking the agent to read every one.
fn base_setup_chat(
    projects: &[serde_json::Value],
) -> Option<zuse_viewport::cloud_repositories::StartSetupChat> {
    use zuse_viewport::cloud_repositories::{
        FirstChatRepository, StartSetupChat, setup_chat_prompt,
    };
    let mut projects: Vec<&serde_json::Value> = projects
        .iter()
        .filter(|p| p["projectId"].as_str().is_some_and(|id| !id.is_empty()))
        .collect();
    projects.sort_by_key(|p| std::cmp::Reverse(p["createdAt"].as_i64().unwrap_or(0)));
    let text = |p: &serde_json::Value, key: &str| p[key].as_str().unwrap_or_default().to_owned();
    let first = projects.first()?;
    let names: Vec<String> = projects
        .iter()
        .map(|p| text(p, "repositoryIdentity").replace("github.com/", ""))
        .collect();
    Some(StartSetupChat {
        repository: FirstChatRepository {
            project_id: text(first, "projectId"),
            repository_identity: text(first, "repositoryIdentity"),
            repository_url: text(first, "repositoryUrl"),
            display_name: text(first, "displayName"),
            default_branch: Some(text(first, "defaultBranch"))
                .filter(|b| !b.is_empty())
                .unwrap_or_else(|| "main".into()),
        },
        prompt: Some(setup_chat_prompt(&names)),
    })
}

/// A focusable button: a tab stop with a focus ring. GPUI activates the
/// focused control's click on Enter or Space key-up; the key-down stops here
/// so it doesn't also reach the sidebar or the shell.
fn keyboard_button(el: gpui::Stateful<gpui::Div>, ring: gpui::Hsla) -> gpui::Stateful<gpui::Div> {
    el.role(gpui::Role::Button)
        .tab_index(0)
        .focus_visible(move |el| el.border_1().border_color(ring))
        .on_key_down(|event: &gpui::KeyDownEvent, _, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                cx.stop_propagation();
            }
        })
}

impl Shell {
    fn setup_checklist_onboarded(&self, cx: &App) -> bool {
        self.state
            .read(cx)
            .workspace_identity()
            .is_some_and(|w| self.settings.onboarding_completed_workspaces.contains(&w))
    }

    /// Onboarding just finished: its next steps continue in the sidebar.
    pub(super) fn enroll_setup_checklist(&mut self, cx: &mut Context<Self>) {
        let Some(profile) = self.active_sidebar_pin_profile_key(&self.own_rows(), cx) else {
            return;
        };
        if self.settings.setup_checklists.contains_key(&profile) {
            return;
        }
        self.settings.setup_checklists.insert(profile, false);
        self.schedule_save(cx);
        self.sync_setup_checklist(cx);
    }

    /// Called when workspace state changes, and once after constructing a shell.
    pub(super) fn sync_setup_checklist(&mut self, cx: &mut Context<Self>) {
        let Some(profile) = self.active_sidebar_pin_profile_key(&self.own_rows(), cx) else {
            self.setup_cloud = None;
            return;
        };
        let state = self.state.read(cx);
        if !state.spaces_synced || !state.chats_synced || state.cloud_sidebar_loading() {
            return;
        }
        let has_project = !state.spaces.is_empty() || state.has_cloud_sidebar_projects(cx);
        let enrolled = self.settings.setup_checklists.get(&profile).copied();
        if enrolled == Some(true)
            || (enrolled.is_none() && !enrolls(has_project, self.setup_checklist_onboarded(cx)))
        {
            self.setup_cloud = None;
            self.setup_plugins_observation = None;
            return;
        }
        if enrolled.is_none() {
            self.settings
                .setup_checklists
                .insert(profile.clone(), false);
            self.schedule_save(cx);
        }
        if !zuse_viewport::cloud_gate::enabled() {
            return;
        }
        let plugins = settings::plugins::PluginsCard::shared(self.state.clone(), cx);
        if self
            .setup_plugins_observation
            .as_ref()
            .is_none_or(|(previous, _)| previous != &plugins)
        {
            let observation = cx.observe(&plugins, |_, _, cx| cx.notify());
            self.setup_plugins_observation = Some((plugins, observation));
        }
        let state = self.state.read(cx);
        let Some((engine, account)) =
            crate::computers::local_engine(cx).zip(state.cloud_user_id().map(str::to_owned))
        else {
            self.setup_cloud = None;
            return;
        };
        let organization = state.cloud_organization_id().map(str::to_owned);
        let key = (
            profile,
            account.clone(),
            organization.clone(),
            state.runtime_generation,
        );
        if self
            .setup_cloud
            .as_ref()
            .is_some_and(|cloud| cloud.key == key)
        {
            return;
        }
        let watch_key = key.clone();
        let watch = cx.spawn(async move |this, cx| {
            let mut linked = false;
            let mut feed =
                crate::state::change_feed::ChangeFeed::new(account.clone(), organization.clone());
            loop {
                let params = serde_json::json!({
                    "expectedAccountId": account,
                    "expectedOrganizationId": organization,
                });
                // Until linked; the catalog answers without asking GitHub then.
                let github = if linked {
                    None
                } else {
                    engine
                        .client()
                        .call_scoped(methods::CLOUD_GITHUB, params.clone())
                        .await
                        .ok()
                        .and_then(|value| github_linked(&value, &account, organization.as_deref()))
                };
                let machine = engine
                    .client()
                    .call_scoped(methods::CLOUD_MACHINE, params)
                    .await;
                let building = machine.as_ref().is_ok_and(base_computer_building);
                let configured = machine.ok().and_then(|value| {
                    base_computer_configured(&value, &account, organization.as_deref())
                });
                let keep_watching = this
                    .update(cx, |this, cx| {
                        let state = this.state.read(cx);
                        if state.cloud_user_id() != Some(account.as_str())
                            || state.cloud_organization_id() != organization.as_deref()
                            || this.settings.setup_checklists.get(&watch_key.0) == Some(&true)
                        {
                            return false;
                        }
                        let Some(cloud) = this
                            .setup_cloud
                            .as_mut()
                            .filter(|cloud| cloud.key == watch_key)
                        else {
                            return false;
                        };
                        if let Some(configured) = configured
                            && cloud.base_computer != configured
                        {
                            cloud.base_computer = configured;
                            cx.notify();
                        }
                        if let Some(github) = github
                            && cloud.github != github
                        {
                            cloud.github = github;
                            cx.notify();
                        }
                        linked = cloud.github == Some(true);
                        // Set up and built, or not this person's to change,
                        // and GitHub linked or not offered: done.
                        building
                            || !matches!(configured, Some(Some(true) | None))
                            || cloud.github == Some(false)
                    })
                    .unwrap_or(false);
                if !keep_watching {
                    break;
                }
                let executor = cx.background_executor().clone();
                feed.changed(
                    &engine,
                    &executor,
                    &["github", "machine-image"],
                    Duration::from_secs(10),
                    Duration::from_secs(300),
                )
                .await;
            }
        });
        self.setup_cloud = Some(CloudState {
            key,
            base_computer: None,
            github: None,
            _watch: watch,
        });
    }

    fn run_setup_task(&mut self, task: SetupTask, window: &mut Window, cx: &mut Context<Self>) {
        match task {
            SetupTask::LinkGithub => self.link_github(window, cx),
            SetupTask::BaseComputer => {
                let projects = self.state.read(cx).cloud_sidebar_projects(cx);
                match base_setup_chat(&projects) {
                    Some(start) => {
                        self.open_setup_chat(&start, cx);
                    }
                    // A setup chat needs a repository: add one first.
                    None => self.open_settings(SettingsSection::CloudRepositories, cx),
                }
            }
            SetupTask::Project => self.open_add_space(cx),
            SetupTask::Chat => {
                self.open_new_session(None, cx);
                self.state
                    .update(cx, |state, cx| state.select_space(None, cx));
                self.focus_composer(cx);
            }
            SetupTask::Intern => self.pick_new_intern_computer(cx),
            SetupTask::Invite => {
                if let Some(card) = self.workspace_card.clone() {
                    card.update(cx, |card, cx| card.invite_people(cx));
                }
            }
            SetupTask::Plugin => self.open_plugins_page(cx),
        }
    }

    /// Shows "Link your GitHub" in the checklist, as for a member who
    /// hasn't linked theirs. For review fixtures.
    #[doc(hidden)]
    pub fn fixture_github_unlinked(&mut self, cx: &mut Context<Self>) {
        self.fixture_github_linked = Some(false);
        cx.notify();
    }

    /// The composer in front shows a cloud computer that stopped because
    /// this person's GitHub isn't linked, as a cloud chat's would. For
    /// fixtures.
    #[doc(hidden)]
    pub fn fixture_cloud_github_link(&mut self, cx: &mut Context<Self>) {
        let composer = self.conversation_composer(cx);
        composer.update(cx, |composer, cx| {
            composer.set_cloud_status(
                Some((zuse_viewport::CLOUD_GITHUB_LINK_TITLE.to_owned(), false)),
                cx,
            );
            composer.set_cloud_status_actions(true, cx);
            composer.set_cloud_status_link_github(true, cx);
        });
    }

    fn dismiss_setup_checklist(&mut self, profile: &str, cx: &mut Context<Self>) {
        self.settings
            .setup_checklists
            .insert(profile.to_owned(), true);
        self.setup_cloud = None;
        self.schedule_save(cx);
        cx.notify();
    }

    fn toggle_setup_checklist(&mut self, profile: &str, cx: &mut Context<Self>) {
        let collapsed = &mut self.settings.setup_checklists_collapsed;
        if !collapsed.remove(profile) {
            collapsed.insert(profile.to_owned());
        }
        self.schedule_save(cx);
        cx.notify();
    }

    fn setup_signals(&self, has_project: bool, cx: &App) -> Signals {
        let state = self.state.read(cx);
        let cloud = zuse_viewport::cloud_gate::enabled();
        let intern = (!self.intern_computer_choices(cx).is_empty()).then(|| {
            self.row_computers(cx)
                .iter()
                .any(|on| !on.source.read(cx).interns.is_empty())
        });
        let invite = self.workspace_card.as_ref().and_then(|card| {
            let card = card.read(cx);
            (card.can_invite() == Some(true)).then(|| card.has_invited_anyone())
        });
        // Only where the workspace's repositories are on GitHub.
        let github = (cloud && state.has_cloud_sidebar_projects(cx))
            .then(|| self.setup_cloud.as_ref()?.github)
            .flatten()
            .or(self.fixture_github_linked);
        Signals {
            has_project,
            github,
            has_chat: !state.chats.is_empty() || state.has_cloud_sidebar_workspaces(cx),
            base_computer: cloud
                .then(|| self.setup_cloud.as_ref()?.base_computer)
                .flatten(),
            intern,
            invite,
            plugin: cloud.then(|| {
                self.setup_plugins_observation
                    .as_ref()
                    .is_some_and(|(plugins, _)| plugins.read(cx).has_installed_plugin())
            }),
        }
    }

    pub(super) fn render_setup_checklist(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let profile = self.active_sidebar_pin_profile_key(&self.own_rows(), cx)?;
        let state = self.state.read(cx);
        let enrolled = self.settings.setup_checklists.get(&profile).copied();
        let previous = self
            .setup_checklist_shown
            .borrow()
            .as_ref()
            .filter(|(shown, _)| *shown == profile)
            .map(|(_, tasks)| tasks.clone());
        let loading = !state.spaces_synced || !state.chats_synced || state.cloud_sidebar_loading();
        let tasks = if loading {
            // Do not enroll an existing workspace while its project list is
            // loading; one already showing keeps what it last drew.
            if enrolled == Some(true) {
                return None;
            }
            previous?
        } else {
            let has_project = !state.spaces.is_empty() || state.has_cloud_sidebar_projects(cx);
            let enrolls_now = enrolls(has_project, self.setup_checklist_onboarded(cx));
            let tasks = steady(
                previous.as_ref(),
                tasks(self.setup_signals(has_project, cx)),
            );
            if !visible(enrolled, enrolls_now, &tasks) {
                *self.setup_checklist_shown.borrow_mut() = None;
                return None;
            }
            tasks
        };
        *self.setup_checklist_shown.borrow_mut() = Some((profile.clone(), tasks.clone()));
        let done = tasks.iter().filter(|(_, done)| *done).count();
        let total = tasks.len();
        let next = tasks.iter().find(|(_, done)| !done)?.0;
        let collapsed = self.settings.setup_checklists_collapsed.contains(&profile);
        let hover = theme.glass_hover();
        let ring = theme.accent;
        // Rows line their icons up with the sidebar's nav rows above. Every
        // control is a tab stop that Enter or Space activates.
        let row = |id: gpui::ElementId| {
            keyboard_button(div().id(id), ring)
                .cursor_pointer()
                .h(px(28.))
                .px(px(6.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(SIDEBAR_ROW_RADIUS))
                .hover(move |s| s.bg(hover))
        };
        let percent = u8::try_from(done * 100 / total.max(1)).unwrap_or(100);
        let progress = format!("{done} of {total} done");

        let header = row("setup-checklist-toggle".into())
            .aria_label(if collapsed {
                "Show Get started"
            } else {
                "Fold Get started"
            })
            .aria_expanded(!collapsed)
            .on_click({
                let profile = profile.clone();
                cx.listener(move |this, _, _, cx| this.toggle_setup_checklist(&profile, cx))
            })
            .child(
                div()
                    .flex_none()
                    .size(px(14.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(crate::loaders::upload_progress_arc(
                        percent.max(4),
                        13.,
                        theme.hairline(0.12),
                        theme.success,
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text_strong)
                    .child("Get started"),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.text_muted)
                    .child(format!("{done}/{total}")),
            )
            .child(
                keyboard_button(div().id("dismiss-setup-checklist"), ring)
                    .aria_label("Hide Get started")
                    .flex_none()
                    .size(px(18.))
                    .mr(px(-2.))
                    .rounded(px(4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .tip("Hide for this workspace")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.dismiss_setup_checklist(&profile, cx);
                    }))
                    .child(icon(icons::CLOSE).size(px(9.)).text_color(theme.text_muted)),
            )
            .tip(progress);

        // Finished steps fold away; the header's count keeps the score.
        let rows = (!collapsed).then(|| {
            tasks
                .iter()
                .copied()
                .enumerate()
                .filter(|(_, (_, done))| !done)
                .map(|(index, (task, _))| {
                    let is_next = task == next;
                    row(("setup-task", index).into())
                        .aria_label(task.label())
                        .when(is_next, |row| row.bg(theme.hairline(0.05)))
                        .text_color(if is_next {
                            theme.text_strong
                        } else {
                            theme.text_muted
                        })
                        .tip(task.detail())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.run_setup_task(task, window, cx)
                        }))
                        .child(
                            div()
                                .flex_none()
                                .size(px(14.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(div().size(px(11.)).rounded_full().border_1().border_color(
                                    if is_next {
                                        theme.text_muted
                                    } else {
                                        theme.text_faint
                                    },
                                )),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(task.label()))
                })
                .collect::<Vec<_>>()
        });

        Some(
            div()
                .id("setup-checklist")
                .flex_none()
                .mx(px(6.))
                .mb(px(4.))
                .p(px(2.))
                .flex()
                .flex_col()
                .gap(px(1.))
                .rounded(px(SIDEBAR_ROW_RADIUS + 2.))
                .bg(theme.hairline(0.035))
                .text_size(crate::typography::text_sm())
                .child(header)
                .children(rows.into_iter().flatten())
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refresh_keeps_drawn_tasks_while_their_signals_reload() {
        let before = vec![
            (SetupTask::BaseComputer, false),
            (SetupTask::Chat, true),
            (SetupTask::Plugin, false),
        ];
        // Mid-refresh the base computer and plugin signals are unknown.
        let now = vec![(SetupTask::Chat, true)];
        assert_eq!(steady(Some(&before), now), before);
        // A real change still lands.
        let now = vec![
            (SetupTask::BaseComputer, true),
            (SetupTask::Chat, true),
            (SetupTask::Plugin, false),
        ];
        assert_eq!(steady(Some(&before), now.clone()), now);
        assert_eq!(steady(None, now.clone()), now);
    }

    fn order(signals: Signals) -> Vec<SetupTask> {
        tasks(signals).into_iter().map(|(task, _)| task).collect()
    }

    #[test]
    fn tasks_that_do_not_apply_are_left_out() {
        // A local-only build: projects and chats.
        assert_eq!(
            order(Signals::default()),
            [SetupTask::Project, SetupTask::Chat]
        );
        let everything = Signals {
            github: Some(false),
            base_computer: Some(false),
            intern: Some(false),
            invite: Some(true),
            plugin: Some(false),
            ..Default::default()
        };
        assert_eq!(
            order(everything),
            [
                SetupTask::LinkGithub,
                SetupTask::BaseComputer,
                SetupTask::Project,
                SetupTask::Chat,
                SetupTask::Intern,
                SetupTask::Invite,
                SetupTask::Plugin
            ]
        );
        let derived = tasks(everything);
        assert_eq!(
            derived.iter().filter(|(_, done)| *done).count(),
            1,
            "only the invite is done"
        );
    }

    #[test]
    fn onboarding_enrolls_a_workspace_that_already_has_projects() {
        let open = tasks(Signals {
            has_project: true,
            ..Default::default()
        });
        // A new, empty workspace, or one that finished onboarding.
        assert!(visible(None, enrolls(false, false), &open));
        assert!(visible(None, enrolls(true, true), &open));
        // An established workspace that never onboarded here stays quiet.
        assert!(!visible(None, enrolls(true, false), &open));
        // Enrollment survives adding a project; hiding wins.
        assert!(visible(Some(false), false, &open));
        assert!(!visible(Some(true), true, &open));
        // Everything done: nothing to show.
        let finished = tasks(Signals {
            has_project: true,
            has_chat: true,
            ..Default::default()
        });
        assert!(!visible(Some(false), true, &finished));
    }

    #[test]
    fn dismissal_and_folding_round_trip_per_workspace() {
        let mut settings = UiSettings::default();
        settings.setup_checklists.insert("local".into(), true);
        settings
            .setup_checklists
            .insert("synced:org:user".into(), false);
        settings
            .setup_checklists_collapsed
            .insert("synced:org:user".into());
        let saved = serde_json::to_string(&settings).unwrap();
        let loaded: UiSettings = serde_json::from_str(&saved).unwrap();
        let open = tasks(Signals::default());
        assert!(!visible(
            loaded.setup_checklists.get("local").copied(),
            true,
            &open
        ));
        assert!(visible(
            loaded.setup_checklists.get("synced:org:user").copied(),
            false,
            &open
        ));
        // Folding is per workspace too.
        assert!(
            loaded
                .setup_checklists_collapsed
                .contains("synced:org:user")
        );
        assert!(!loaded.setup_checklists_collapsed.contains("local"));
    }

    #[test]
    fn base_computer_is_set_up_once_a_script_is_saved_and_builds() {
        use serde_json::json;
        let reply = |data: serde_json::Value| json!({"accountId": "alice", "organizationId": "team", "data": data});
        let machine = |script: &str, image: &str| {
            reply(json!({"recipe": {"setupScript": script}, "imageState": image, "canEdit": true}))
        };
        let check =
            |value: serde_json::Value| base_computer_configured(&value, "alice", Some("team"));
        assert_eq!(check(machine("", "ready")), Some(Some(false)));
        assert_eq!(check(machine("  \n", "none")), Some(Some(false)));
        assert_eq!(
            check(machine("apt-get install -y jq", "building")),
            Some(Some(true))
        );
        assert_eq!(
            check(machine("apt-get install -y jq", "ready")),
            Some(Some(true))
        );
        assert_eq!(
            check(machine("apt-get install -y jq", "failed")),
            Some(Some(false))
        );
        // A build still running may fail: the watch keeps reading it.
        assert!(base_computer_building(&machine(
            "apt-get install -y jq",
            "building"
        )));
        assert!(base_computer_building(&machine(
            "apt-get install -y jq",
            "queued"
        )));
        assert!(!base_computer_building(&machine(
            "apt-get install -y jq",
            "ready"
        )));
        // Members who can't change it don't get the task.
        assert_eq!(
            check(reply(
                json!({"recipe": {"setupScript": ""}, "imageState": "none", "canEdit": false})
            )),
            Some(None)
        );
        // A reply about another account or workspace is ignored.
        assert_eq!(
            base_computer_configured(&machine("", "ready"), "bob", Some("team")),
            None
        );
        assert_eq!(
            base_computer_configured(&machine("", "ready"), "alice", None),
            None
        );
    }

    #[test]
    fn the_base_setup_chat_starts_on_the_newest_repository() {
        use serde_json::json;
        let project = |id: &str, name: &str, created: i64| {
            json!({"projectId": id, "repositoryIdentity": format!("github.com/{name}"),
                "repositoryUrl": format!("https://github.com/{name}"), "displayName": name,
                "defaultBranch": "main", "createdAt": created})
        };
        assert!(base_setup_chat(&[]).is_none());
        let start =
            base_setup_chat(&[project("old", "acme/api", 1), project("new", "acme/web", 2)])
                .unwrap();
        assert_eq!(start.repository.project_id, "new");
        assert!(
            start
                .prompt
                .unwrap()
                .starts_with("Set up my base computer for acme/web and acme/api.")
        );
    }

    #[test]
    fn a_member_links_their_own_github() {
        use serde_json::json;
        let reply = |data: serde_json::Value| json!({"accountId": "alice", "organizationId": "team", "data": data});
        let check = |value: serde_json::Value| github_linked(&value, "alice", Some("team"));
        assert_eq!(
            check(reply(
                json!({"configured": true, "user": null, "installations": [], "repositories": []})
            )),
            Some(Some(false))
        );
        assert_eq!(
            check(reply(json!({"configured": true,
                "user": {"login": "alice", "name": "Alice", "email": "a@example.com"},
                "installations": [], "repositories": []}))),
            Some(Some(true))
        );
        // No GitHub on this server: nothing to link.
        assert_eq!(
            check(reply(
                json!({"configured": false, "installations": [], "repositories": []})
            )),
            Some(None)
        );
        assert_eq!(
            github_linked(&reply(json!({"configured": true})), "bob", Some("team")),
            None
        );
        // Linking comes first; once linked it is ticked off.
        let open = tasks(Signals {
            github: Some(false),
            ..Default::default()
        });
        assert_eq!(open.first(), Some(&(SetupTask::LinkGithub, false)));
        let linked = tasks(Signals {
            github: Some(true),
            ..Default::default()
        });
        assert_eq!(linked.first(), Some(&(SetupTask::LinkGithub, true)));
        // A workspace without GitHub repositories never asks.
        assert!(!order(Signals::default()).contains(&SetupTask::LinkGithub));
    }
}
