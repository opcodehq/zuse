use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SetupTask {
    Project,
    Chat,
    Github,
    CloudComputer,
    Plugin,
}

impl SetupTask {
    fn label(self) -> &'static str {
        match self {
            Self::Project => "Add a project",
            Self::Chat => "Start your first chat",
            Self::Github => "Connect GitHub",
            Self::CloudComputer => "Set up a cloud computer",
            Self::Plugin => "Install a plugin",
        }
    }
}

/// Completion comes from workspace registries and account-scoped setup catalogs.
fn tasks(
    has_project: bool,
    has_chat: bool,
    has_plugin: Option<bool>,
    has_github: Option<bool>,
    has_computer: Option<bool>,
) -> Vec<(SetupTask, bool)> {
    let mut tasks = vec![
        (SetupTask::Project, has_project),
        (SetupTask::Chat, has_chat),
    ];
    if let Some(done) = has_github {
        tasks.push((SetupTask::Github, done));
    }
    if let Some(done) = has_computer {
        tasks.push((SetupTask::CloudComputer, done));
    }
    if let Some(done) = has_plugin {
        tasks.push((SetupTask::Plugin, done));
    }
    tasks
}

fn visible(enrolled: Option<bool>, tasks: &[(SetupTask, bool)]) -> bool {
    enrolled != Some(true)
        && (enrolled.is_some() || !tasks[0].1)
        && tasks.iter().any(|(_, done)| !done)
}

type CloudKey = (String, String, Option<String>, u64);

pub(super) struct CloudState {
    key: CloudKey,
    github_connected: bool,
    _watch: Task<()>,
}

fn github_connected(
    value: serde_json::Value,
    account: &str,
    organization: Option<&str>,
) -> Option<bool> {
    if value["accountId"].as_str() != Some(account)
        || value["organizationId"].as_str() != organization
    {
        return None;
    }
    let catalog: zuse_protocol::cloud_projects::GithubCatalog =
        serde_json::from_value(value["data"].clone()).ok()?;
    Some(
        catalog
            .installations
            .iter()
            .any(|installation| !installation.suspended),
    )
}

/// The account/workspace-scoped CLOUD_WORKSPACES catalog contains managed
/// runtimes. A queued request has not established a computer yet; ready and
/// paused records have. Device enrollment is unrelated to this catalog.
fn managed_cloud_computer(workspaces: &[serde_json::Value]) -> bool {
    workspaces.iter().any(|workspace| {
        workspace["providerId"] == "boxd"
            && workspace["workspaceId"]
                .as_str()
                .is_some_and(|id| !id.is_empty())
            && matches!(workspace["state"].as_str(), Some("ready" | "paused"))
            && !matches!(
                workspace["desiredState"].as_str(),
                Some("deleted" | "archived")
            )
    })
}

impl Shell {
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
        let has_project = !state.spaces.is_empty() || !state.cloud_sidebar_projects(cx).is_empty();
        let enrolled = self.settings.setup_checklists.get(&profile).copied();
        if enrolled == Some(true) || (enrolled.is_none() && has_project) {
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
            .is_some_and(|github| github.key == key)
        {
            return;
        }
        let watch_key = key.clone();
        let watch = cx.spawn(async move |this, cx| {
            loop {
                let params = serde_json::json!({
                    "expectedAccountId": account,
                    "expectedOrganizationId": organization,
                });
                let github = engine
                    .client()
                    .call_scoped(methods::CLOUD_GITHUB, params)
                    .await;
                let connected = github
                    .ok()
                    .and_then(|value| github_connected(value, &account, organization.as_deref()));
                if !this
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
                        let before = cloud.github_connected;
                        if let Some(connected) = connected {
                            cloud.github_connected = connected;
                        }
                        if before != cloud.github_connected {
                            cx.notify();
                        }
                        true
                    })
                    .unwrap_or(false)
                {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_secs(10))
                    .await;
            }
        });
        self.setup_cloud = Some(CloudState {
            key,
            github_connected: false,
            _watch: watch,
        });
    }

    fn run_setup_task(&mut self, task: SetupTask, window: &mut Window, cx: &mut Context<Self>) {
        match task {
            SetupTask::Project => self.open_add_space(cx),
            SetupTask::Chat => {
                self.open_new_session(None, cx);
                self.state
                    .update(cx, |state, cx| state.select_space(None, cx));
                self.focus_composer(cx);
            }
            SetupTask::Github => self.open_cloud_onboarding(Some("repositories"), window, cx),
            SetupTask::CloudComputer => self.open_cloud_onboarding(None, window, cx),
            SetupTask::Plugin => self.open_plugins_page(cx),
        }
    }

    fn dismiss_setup_checklist(&mut self, profile: &str, cx: &mut Context<Self>) {
        self.settings
            .setup_checklists
            .insert(profile.to_owned(), true);
        self.setup_cloud = None;
        self.schedule_save(cx);
        cx.notify();
    }

    pub(super) fn render_setup_checklist(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let profile = self.active_sidebar_pin_profile_key(&self.own_rows(), cx)?;
        let state = self.state.read(cx);
        // Do not enroll an existing workspace while its project list is loading.
        if !state.spaces_synced || !state.chats_synced || state.cloud_sidebar_loading() {
            return None;
        }
        let has_project = !state.spaces.is_empty() || !state.cloud_sidebar_projects(cx).is_empty();
        let has_chat = !state.chats.is_empty() || !state.cloud_sidebar_workspaces(cx).is_empty();
        let enrolled = self.settings.setup_checklists.get(&profile).copied();
        if enrolled == Some(true) || (enrolled.is_none() && has_project) {
            return None;
        }
        let cloud = zuse_viewport::cloud_gate::enabled();
        let has_plugin = cloud.then(|| {
            self.setup_plugins_observation
                .as_ref()
                .is_some_and(|(plugins, _)| plugins.read(cx).has_installed_plugin())
        });
        let has_github = cloud.then(|| {
            self.setup_cloud
                .as_ref()
                .is_some_and(|github| github.github_connected)
        });
        let has_computer =
            cloud.then(|| managed_cloud_computer(&state.cloud_sidebar_workspaces(cx)));
        let tasks = tasks(has_project, has_chat, has_plugin, has_github, has_computer);
        if !visible(enrolled, &tasks) {
            return None;
        }
        let done = tasks.iter().filter(|(_, done)| *done).count();
        let next = tasks.iter().find(|(_, done)| !done)?.0;
        let rows =
            tasks
                .iter()
                .copied()
                .enumerate()
                .map(|(index, (task, done))| {
                    div()
                        .id(("setup-task", index))
                        .role(gpui::Role::Button)
                        .aria_label(task.label())
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .py(px(5.))
                        .text_color(if done { theme.text_faint } else { theme.text })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.run_setup_task(task, window, cx)
                        }))
                        .child(
                            div()
                                .size(px(14.))
                                .rounded_full()
                                .border_1()
                                .border_color(theme.text_faint)
                                .when(done, |circle| {
                                    circle.child(icon(icons::CHECK).size(px(12.)))
                                }),
                        )
                        .child(task.label())
                })
                .collect::<Vec<_>>();
        Some(
            div()
                .id("setup-checklist")
                .flex_none()
                .mx(px(8.))
                .mb(px(8.))
                .p(px(12.))
                .rounded(px(12.))
                .bg(theme.bg)
                .border_1()
                .border_color(theme.border)
                .text_size(crate::typography::text_sm())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(theme.text_strong)
                                .child("Finish setting up"),
                        )
                        .child(
                            div()
                                .id("dismiss-setup-checklist")
                                .aria_label("Dismiss setup checklist")
                                .role(gpui::Role::Button)
                                .cursor_pointer()
                                .p(px(4.))
                                .tip("Dismiss setup checklist")
                                .child(
                                    icon(icons::CLOSE)
                                        .size(px(12.))
                                        .text_color(theme.text_muted),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.dismiss_setup_checklist(&profile, cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .mt(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .h(px(3.))
                                .rounded_full()
                                .bg(theme.border)
                                .child(
                                    div()
                                        .h_full()
                                        .w(gpui::relative(done as f32 / tasks.len() as f32))
                                        .rounded_full()
                                        .bg(theme.text_muted),
                                ),
                        )
                        .child(
                            div()
                                .text_color(theme.text_muted)
                                .child(format!("{done} of {}", tasks.len())),
                        ),
                )
                .child(div().my(px(8.)).children(rows))
                .child(
                    popover::btn_primary(theme, next.label())
                        .id("setup-next-task")
                        .role(gpui::Role::Button)
                        .aria_label(next.label())
                        .w_full()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.run_setup_task(next, window, cx)
                        })),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_completion_tracks_each_registry_independently() {
        for mask in 0..32 {
            let states = [
                mask & 1 != 0,
                mask & 2 != 0,
                mask & 4 != 0,
                mask & 8 != 0,
                mask & 16 != 0,
            ];
            let derived = tasks(
                states[0],
                states[1],
                Some(states[4]),
                Some(states[2]),
                Some(states[3]),
            );
            assert_eq!(
                derived.iter().map(|(_, done)| *done).collect::<Vec<_>>(),
                states
            );
            assert_eq!(
                derived
                    .iter()
                    .find(|(_, done)| !done)
                    .map(|(task, _)| *task),
                [
                    SetupTask::Project,
                    SetupTask::Chat,
                    SetupTask::Github,
                    SetupTask::CloudComputer,
                    SetupTask::Plugin
                ]
                .into_iter()
                .zip(states)
                .find(|(_, done)| !done)
                .map(|(task, _)| task)
            );
        }
    }

    #[test]
    fn enrollment_survives_adding_a_project_and_dismissal_wins() {
        assert!(visible(None, &tasks(false, false, Some(false), None, None)));
        assert!(!visible(None, &tasks(true, false, Some(false), None, None)));
        assert!(visible(
            Some(false),
            &tasks(true, false, Some(false), None, None)
        ));
        assert!(!visible(
            Some(true),
            &tasks(false, false, Some(false), None, None)
        ));
        assert!(!visible(
            Some(false),
            &tasks(true, true, Some(true), None, None)
        ));
    }
    #[test]
    fn dismissal_round_trips_without_affecting_another_workspace() {
        let mut settings = UiSettings::default();
        settings.setup_checklists.insert("local".into(), true);
        settings
            .setup_checklists
            .insert("synced:org:user".into(), false);
        let saved = serde_json::to_string(&settings).unwrap();
        let loaded: UiSettings = serde_json::from_str(&saved).unwrap();
        assert!(!visible(
            loaded.setup_checklists.get("local").copied(),
            &tasks(false, false, Some(false), None, None)
        ));
        assert!(visible(
            loaded.setup_checklists.get("synced:org:user").copied(),
            &tasks(false, false, Some(false), None, None)
        ));
    }
    #[test]
    fn local_only_builds_can_finish_without_plugins() {
        let derived = tasks(true, true, None, None, None);
        assert_eq!(derived.len(), 2);
        assert!(!visible(Some(false), &derived));
    }
    #[test]
    fn github_requires_an_active_installation_in_the_current_account() {
        let catalog = |installations| {
            serde_json::json!({
                "accountId": "alice", "organizationId": "workspace",
                "data": {"configured": true, "installations": installations, "repositories": []}
            })
        };
        let installation = |suspended| {
            serde_json::json!({
                "installationId": 1, "accountLogin": "alice", "accountType": "User",
                "repositorySelection": "all", "suspended": suspended
            })
        };
        assert_eq!(
            github_connected(catalog(serde_json::json!([])), "alice", Some("workspace")),
            Some(false)
        );
        assert_eq!(
            github_connected(
                catalog(serde_json::json!([installation(true)])),
                "alice",
                Some("workspace")
            ),
            Some(false)
        );
        assert_eq!(
            github_connected(
                catalog(serde_json::json!([installation(false)])),
                "alice",
                Some("workspace")
            ),
            Some(true)
        );
        assert_eq!(
            github_connected(
                catalog(serde_json::json!([installation(false)])),
                "bob",
                Some("workspace")
            ),
            None
        );
        assert_eq!(
            github_connected(
                catalog(serde_json::json!([installation(false)])),
                "alice",
                Some("other")
            ),
            None
        );
    }

    #[test]
    fn computer_completion_requires_a_managed_runtime() {
        use serde_json::json;
        let machine = |state: &str| {
            json!({
                "workspaceId": "managed-task", "providerId": "boxd", "state": state,
                "desiredState": "ready"
            })
        };
        assert!(!managed_cloud_computer(&[]));
        assert!(!managed_cloud_computer(&[
            json!({"deviceId": "desktop", "connected": true})
        ]));
        assert!(managed_cloud_computer(&[machine("ready")]));
        assert!(managed_cloud_computer(&[machine("paused")]));
        for state in ["queued", "setup", "failed", "deleted", "archived"] {
            assert!(!managed_cloud_computer(&[machine(state)]), "{state}");
        }
        let mut archived = machine("ready");
        archived["desiredState"] = json!("archived");
        assert!(!managed_cloud_computer(&[archived]));
        let mut local = machine("ready");
        local["providerId"] = json!("local");
        assert!(!managed_cloud_computer(&[local]));
    }
}
