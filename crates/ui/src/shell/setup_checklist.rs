use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SetupTask {
    Project,
    Chat,
    Plugin,
}

impl SetupTask {
    fn label(self) -> &'static str {
        match self {
            Self::Project => "Add a project",
            Self::Chat => "Start your first chat",
            Self::Plugin => "Install a plugin",
        }
    }
}

/// Inputs come from the workspace's project/chat registry and plugin snapshot.
fn tasks(has_project: bool, has_chat: bool, has_plugin: Option<bool>) -> Vec<(SetupTask, bool)> {
    let mut tasks = vec![
        (SetupTask::Project, has_project),
        (SetupTask::Chat, has_chat),
    ];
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

impl Shell {
    fn run_setup_task(&mut self, task: SetupTask, cx: &mut Context<Self>) {
        match task {
            SetupTask::Project => self.open_add_space(cx),
            SetupTask::Chat => {
                self.open_new_session(None, cx);
                self.state
                    .update(cx, |state, cx| state.select_space(None, cx));
                self.focus_composer(cx);
            }
            SetupTask::Plugin => self.open_plugins_page(cx),
        }
    }

    pub(super) fn render_setup_checklist(
        &mut self,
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
        let has_plugin = if zuse_viewport::cloud_gate::enabled() {
            let plugins = settings::plugins::PluginsCard::shared(self.state.clone(), cx);
            if self
                .setup_plugins_observation
                .as_ref()
                .is_none_or(|(previous, _)| previous != &plugins)
            {
                let observation = cx.observe(&plugins, |_, _, cx| cx.notify());
                self.setup_plugins_observation = Some((plugins.clone(), observation));
            }
            Some(plugins.read(cx).has_installed_plugin())
        } else {
            None
        };
        let tasks = tasks(has_project, has_chat, has_plugin);
        if !visible(enrolled, &tasks) {
            return None;
        }
        if enrolled.is_none() {
            self.settings
                .setup_checklists
                .insert(profile.clone(), false);
            self.schedule_save(cx);
        }
        let done = tasks.iter().filter(|(_, done)| *done).count();
        let next = tasks.iter().find(|(_, done)| !done)?.0;
        let rows = tasks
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
                    .tip(task.label())
                    .on_click(cx.listener(move |this, _, _, cx| this.run_setup_task(task, cx)))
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
                                    this.settings.setup_checklists.insert(profile.clone(), true);
                                    this.schedule_save(cx);
                                    cx.notify();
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
                        .on_click(cx.listener(move |this, _, _, cx| this.run_setup_task(next, cx))),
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
        for mask in 0..8 {
            let states = [mask & 1 != 0, mask & 2 != 0, mask & 4 != 0];
            let derived = tasks(states[0], states[1], Some(states[2]));
            assert_eq!(
                derived.iter().map(|(_, done)| *done).collect::<Vec<_>>(),
                states
            );
            assert_eq!(
                derived
                    .iter()
                    .find(|(_, done)| !done)
                    .map(|(task, _)| *task),
                [SetupTask::Project, SetupTask::Chat, SetupTask::Plugin]
                    .into_iter()
                    .zip(states)
                    .find(|(_, done)| !done)
                    .map(|(task, _)| task)
            );
        }
    }

    #[test]
    fn enrollment_survives_adding_a_project_and_dismissal_wins() {
        assert!(visible(None, &tasks(false, false, Some(false))));
        assert!(!visible(None, &tasks(true, false, Some(false))));
        assert!(visible(Some(false), &tasks(true, false, Some(false))));
        assert!(!visible(Some(true), &tasks(false, false, Some(false))));
        assert!(!visible(Some(false), &tasks(true, true, Some(true))));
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
            &tasks(false, false, Some(false))
        ));
        assert!(visible(
            loaded.setup_checklists.get("synced:org:user").copied(),
            &tasks(false, false, Some(false))
        ));
    }
    #[test]
    fn local_only_builds_can_finish_without_plugins() {
        let derived = tasks(true, true, None);
        assert_eq!(derived.len(), 2);
        assert!(!visible(Some(false), &derived));
    }
}
