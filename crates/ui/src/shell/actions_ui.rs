use super::*;
use crate::localization::message as tr;
use zuse_i18n::messages as msg;

use zuse_protocol::{
    ProjectAction, ProjectActionDraft, ProjectActionIcon, ProjectActionRun, ProjectActionsSnapshot,
    ProjectEnvironment, WorktreeEnvironment, WorktreeFileCopy, WorktreeTeardown,
};

use crate::project_actions::{
    ACTION_ICONS, ProjectActionEditor, ProjectActionsKey, ProjectActionsStatus,
    ProjectEnvironmentEditor, action_icon, draft_from_action,
};

#[derive(Clone)]
struct ProjectActionContext {
    key: ProjectActionsKey,
    chat_id: String,
    target_device_id: Option<String>,
}

impl ChatSurface {
    pub(super) fn attach_worktree_setup(
        &mut self,
        chat_id: String,
        setup_action: Option<ProjectActionRun>,
        setup_error: Option<String>,
        target_device_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if setup_action.is_none() && setup_error.is_none() {
            // No setup output will say what became of the project's files.
            self.report_copied_files(&chat_id, target_device_id.as_deref(), cx);
        }
        if let Some(error) = setup_error {
            self.show_notice(
                crate::toast::ToastKind::Error,
                format!("Setup action failed: {error}"),
                cx,
            );
        }
        let Some(run) = setup_action else {
            cx.notify();
            return;
        };

        let panel = self.terminal_panel(cx);
        let title = format!("{} (setup)", run.action_name);
        let tab = panel.update(cx, |panel, cx| {
            panel.reserve_tab_for_chat(chat_id.clone(), title, cx)
        });
        let attached = panel.update(cx, |panel, cx| {
            panel.attach_reserved_session(&chat_id, tab, run.terminal, target_device_id, cx)
        });
        if !attached {
            self.show_notice(
                crate::toast::ToastKind::Error,
                "Setup action started, but its terminal could not be attached",
                cx,
            );
        }

        let selected = self.chat.active_chat == chat_id;
        self.chat
            .panels
            .update(&chat_id, |panels| panels.terminal_open = true);
        if selected {
            self.chat.terminal_tween = None;
            self.chat.terminal_tween_task = None;
            panel.update(cx, |panel, cx| panel.set_open(true, cx));
            panel.update(cx, |panel, cx| panel.select_tab_by_key(tab, cx));
        }
        cx.notify();
    }

    fn report_copied_files(
        &mut self,
        chat_id: &str,
        target_device_id: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let Some(engine) = self.source().read(cx).engine().cloned() else {
            return;
        };
        let mut params = serde_json::json!({ "chatId": chat_id });
        if let Some(target) = target_device_id {
            params["targetDeviceId"] = target.into();
        }
        cx.spawn(async move |this, cx| {
            let environment = engine
                .client()
                .call_as::<Option<WorktreeEnvironment>>(methods::GET_WORKTREE_ENVIRONMENT, params)
                .await;
            let Ok(Some(environment)) = environment else {
                return;
            };
            if let Some(line) = copied_files(&environment.files) {
                this.update(cx, |this, cx| {
                    this.show_notice(crate::toast::ToastKind::Info, line, cx)
                })
                .ok();
            }
        })
        .detach();
    }

    /// Keep a finished teardown's output with its archived chat.
    pub(super) fn attach_worktree_teardown(
        &mut self,
        chat_id: String,
        teardown: &WorktreeTeardown,
        cx: &mut Context<Self>,
    ) {
        let Some(terminal_id) = teardown.terminal_id.clone() else {
            return;
        };
        let target = {
            let state = self.source().read(cx);
            let Some(chat) = state.chats.iter().find(|chat| chat.id == chat_id) else {
                return;
            };
            (state.local_device_id.as_deref() != Some(chat.device_id.as_str()))
                .then(|| chat.device_id.clone())
        };
        let title = "Teardown".to_string();
        let session = zuse_protocol::TerminalSession {
            id: terminal_id,
            cwd: String::new(),
            shell: String::new(),
            title: Some(title.clone()),
        };
        let panel = self.terminal_panel(cx);
        panel.update(cx, |panel, cx| {
            let tab = panel.reserve_tab_for_chat(chat_id.clone(), title, cx);
            panel.attach_reserved_session(&chat_id, tab, session, target, cx);
        });
    }

    fn project_action_context(&self, cx: &App) -> Option<ProjectActionContext> {
        let state = self.source().read(cx);
        let chat = state.selected_chat_row()?;
        let space_id = chat.space_id.clone()?;
        let space = state.space_row(&space_id)?;
        if space.device_id != chat.device_id {
            return None;
        }
        let target_device_id = (state.local_device_id.as_deref() != Some(chat.device_id.as_str()))
            .then(|| chat.device_id.clone());
        Some(ProjectActionContext {
            key: ProjectActionsKey {
                device_id: chat.device_id.clone(),
                space_id,
            },
            chat_id: chat.id.clone(),
            target_device_id,
        })
    }

    pub(super) fn ensure_project_actions(&mut self, cx: &mut Context<Self>) {
        let context = self.project_action_context(cx);
        let key = context.as_ref().map(|context| context.key.clone());
        let changed = self.chat.project_actions.activate(key.clone());
        let needs_load = key.as_ref().is_some_and(|key| {
            !self.chat.project_actions.cache.contains_key(key)
                || matches!(
                    self.chat.project_actions.cache.get(key),
                    Some(ProjectActionsStatus::Idle)
                )
        });
        if (changed || needs_load)
            && let Some(context) = context
        {
            self.refresh_project_actions(context, cx);
        }
    }

    fn refresh_project_actions(&mut self, context: ProjectActionContext, cx: &mut Context<Self>) {
        let Some(engine) = self.source().read(cx).engine().cloned() else {
            self.chat
                .project_actions
                .mark_unavailable(&context.key, "Engine not connected".into());
            cx.notify();
            return;
        };
        let generation = self.chat.project_actions.begin_load(&context.key);
        let params = project_action_params(
            serde_json::json!({ "spaceId": context.key.space_id }),
            &context.target_device_id,
        );
        let key = context.key.clone();
        self.chat.project_actions.request_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call_as::<ProjectActionsSnapshot>(methods::LIST_PROJECT_ACTIONS, params)
                .await
                .map_err(|err| err.to_string());
            this.update(cx, |shell, cx| {
                if shell
                    .chat
                    .project_actions
                    .accept_load(&key, generation, result)
                {
                    cx.notify();
                }
            })
            .ok();
        }));
        cx.notify();
    }

    fn close_project_actions_menu(&mut self, cx: &mut Context<Self>) {
        if self.chat.project_actions.menu.begin_close() {
            popover::reap_popup(cx, |shell: &mut ChatSurface| {
                &mut shell.chat.project_actions.menu
            });
        }
        cx.notify();
    }

    pub(super) fn open_project_action_editor(
        &mut self,
        action: Option<ProjectAction>,
        import: Option<ProjectActionDraft>,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = self.chat.project_actions.active.clone() else {
            return;
        };
        self.close_project_actions_menu(cx);
        let action_id = action.as_ref().map(|action| action.id.clone());
        let draft =
            action
                .as_ref()
                .map(draft_from_action)
                .or(import)
                .unwrap_or(ProjectActionDraft {
                    name: String::new(),
                    command: String::new(),
                    icon: ProjectActionIcon::Play,
                    run_on_worktree_create: false,
                    run_on_worktree_remove: false,
                });
        let name = cx.new(|cx| ComposerInput::new("Action name", cx));
        name.update(cx, |input, cx| input.set_text(draft.name, cx));
        let command = cx.new(|cx| ComposerInput::new("Command", cx));
        command.update(cx, |input, cx| input.set_text(draft.command, cx));
        let name_events = cx.subscribe(
            &name,
            |_: &mut ChatSurface, _, _: &crate::composer::ComposerInputEvent, cx| cx.notify(),
        );
        let command_events = cx.subscribe(
            &command,
            |_: &mut ChatSurface, _, _: &crate::composer::ComposerInputEvent, cx| cx.notify(),
        );
        self.chat.project_actions.editor = Some(ProjectActionEditor {
            key,
            action_id,
            name,
            command,
            icon: draft.icon,
            run_on_worktree_create: draft.run_on_worktree_create,
            run_on_worktree_remove: draft.run_on_worktree_remove,
            error: None,
            saving: false,
            focus_pending: true,
            confirm_delete: false,
            _name_events: name_events,
            _command_events: command_events,
        });
        cx.notify();
    }

    fn save_project_action(&mut self, cx: &mut Context<Self>) {
        let source = self.source();
        let Some(context) = self.project_action_context(cx) else {
            if let Some(editor) = self.chat.project_actions.editor.as_mut() {
                editor.error = Some("Project action is no longer available".into());
                cx.notify();
            }
            return;
        };
        let Some(editor) = self.chat.project_actions.editor.as_mut() else {
            return;
        };
        if editor.saving {
            return;
        }
        let name = editor.name.read(cx).text().trim().to_string();
        let command = editor.command.read(cx).text().trim().to_string();
        let error = if name.is_empty() {
            Some("Action name is required".to_string())
        } else if name.chars().count() > 80 {
            Some("Action name must not exceed 80 characters".to_string())
        } else if command.is_empty() {
            Some("Action command is required".to_string())
        } else if command.len() > 16 * 1024 {
            Some("Action command must not exceed 16384 bytes".to_string())
        } else {
            None
        };
        if let Some(error) = error {
            editor.error = Some(error);
            cx.notify();
            return;
        }
        if context.key != editor.key {
            editor.error = Some("The selected project changed".into());
            cx.notify();
            return;
        }
        let Some(engine) = source.read(cx).engine().cloned() else {
            editor.error = Some("Engine not connected".into());
            cx.notify();
            return;
        };
        let draft = ProjectActionDraft {
            name,
            command,
            icon: editor.icon,
            run_on_worktree_create: editor.run_on_worktree_create,
            run_on_worktree_remove: editor.run_on_worktree_remove,
        };
        let action_id = editor.action_id.clone();
        editor.saving = true;
        editor.error = None;
        if let Some(snapshot) = self.chat.project_actions.active_snapshot().cloned() {
            self.chat
                .project_actions
                .cache
                .insert(context.key.clone(), ProjectActionsStatus::Saving(snapshot));
        }
        let params = project_action_params(
            serde_json::json!({
                "spaceId": context.key.space_id,
                "actionId": action_id,
                "action": draft,
            }),
            &context.target_device_id,
        );
        let key = context.key.clone();
        let mutation_generation = self.chat.project_actions.begin_mutation();
        self.chat.project_actions.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call_as::<ProjectActionsSnapshot>(methods::UPSERT_PROJECT_ACTION, params)
                .await;
            this.update(cx, |shell, cx| {
                if !shell
                    .chat
                    .project_actions
                    .is_current_mutation(&key, mutation_generation)
                {
                    return;
                }
                match result {
                    Ok(snapshot) => {
                        shell
                            .chat
                            .project_actions
                            .cache
                            .insert(key.clone(), ProjectActionsStatus::Ready(snapshot));
                        if shell
                            .chat
                            .project_actions
                            .editor
                            .as_ref()
                            .is_some_and(|editor| editor.key == key && editor.saving)
                        {
                            shell.chat.project_actions.editor = None;
                        }
                    }
                    Err(err) => {
                        let message = err.to_string();
                        shell
                            .chat
                            .project_actions
                            .mark_unavailable(&key, message.clone());
                        if let Some(editor) = shell
                            .chat
                            .project_actions
                            .editor
                            .as_mut()
                            .filter(|editor| editor.key == key && editor.saving)
                        {
                            editor.saving = false;
                            editor.error = Some(message);
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn delete_project_action(&mut self, cx: &mut Context<Self>) {
        let source = self.source();
        let Some(context) = self.project_action_context(cx) else {
            return;
        };
        let Some(editor) = self.chat.project_actions.editor.as_mut() else {
            return;
        };
        let Some(action_id) = editor.action_id.clone() else {
            self.chat.project_actions.editor = None;
            cx.notify();
            return;
        };
        if editor.saving {
            return;
        }
        let Some(engine) = source.read(cx).engine().cloned() else {
            return;
        };
        editor.saving = true;
        let params = project_action_params(
            serde_json::json!({
                "spaceId": context.key.space_id,
                "actionId": action_id,
            }),
            &context.target_device_id,
        );
        let key = context.key.clone();
        let mutation_generation = self.chat.project_actions.begin_mutation();
        self.chat.project_actions.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call_as::<ProjectActionsSnapshot>(methods::DELETE_PROJECT_ACTION, params)
                .await;
            this.update(cx, |shell, cx| {
                if !shell
                    .chat
                    .project_actions
                    .is_current_mutation(&key, mutation_generation)
                {
                    return;
                }
                match result {
                    Ok(snapshot) => {
                        shell
                            .chat
                            .project_actions
                            .cache
                            .insert(key.clone(), ProjectActionsStatus::Ready(snapshot));
                        if shell
                            .chrome
                            .settings
                            .last_project_action_by_space_id
                            .get(&key.space_id)
                            == Some(&action_id)
                        {
                            let space = key.space_id.clone();
                            shell.update_settings(cx, move |settings| {
                                settings.last_project_action_by_space_id.remove(&space);
                            });
                        }
                        if shell
                            .chat
                            .project_actions
                            .editor
                            .as_ref()
                            .is_some_and(|editor| editor.key == key && editor.saving)
                        {
                            shell.chat.project_actions.editor = None;
                        }
                    }
                    Err(err) => {
                        let message = err.to_string();
                        shell
                            .chat
                            .project_actions
                            .mark_unavailable(&key, message.clone());
                        if let Some(editor) = shell
                            .chat
                            .project_actions
                            .editor
                            .as_mut()
                            .filter(|editor| editor.key == key && editor.saving)
                        {
                            editor.saving = false;
                            editor.confirm_delete = false;
                            editor.error = Some(message);
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Reload the active project's actions (the card's retry).
    pub(super) fn retry_project_actions(&mut self, cx: &mut Context<Self>) {
        if let Some(context) = self.project_action_context(cx) {
            self.refresh_project_actions(context, cx);
        }
    }

    pub(super) fn run_project_action(
        &mut self,
        key: &ProjectActionsKey,
        action: ProjectAction,
        cx: &mut Context<Self>,
    ) {
        let Some(context) = self.project_action_context(cx) else {
            return;
        };
        if context.key != *key
            || self.chat.project_actions.active.as_ref() != Some(key)
            || !self
                .chat
                .project_actions
                .active_status()
                .is_some_and(ProjectActionsStatus::can_run)
        {
            return;
        }
        let Some(engine) = self.source().read(cx).engine().cloned() else {
            return;
        };
        self.close_project_actions_menu(cx);

        let panel = self.terminal_panel(cx);
        let tab = panel.update(cx, |panel, cx| {
            panel.reserve_tab_for_chat(context.chat_id.clone(), action.name.clone(), cx)
        });
        self.chat
            .panels
            .update(&context.chat_id, |panels| panels.terminal_open = true);
        self.chat.terminal_tween = None;
        self.chat.terminal_tween_task = None;
        panel.update(cx, |panel, cx| {
            panel.set_open(true, cx);
            panel.select_tab_by_key(tab, cx);
        });

        let params = project_action_params(
            serde_json::json!({
                "spaceId": context.key.space_id,
                "chatId": context.chat_id,
                "actionId": action.id,
                "cols": 80,
                "rows": 24,
            }),
            &context.target_device_id,
        );
        let key = context.key.clone();
        let chat_id = context.chat_id.clone();
        let target = context.target_device_id.clone();
        let action_id = action.id.clone();
        cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call_as::<ProjectActionRun>(methods::RUN_PROJECT_ACTION, params)
                .await;
            match result {
                Ok(run) => {
                    let terminal_id = run.terminal.id.clone();
                    let attached = panel.update(cx, |panel, cx| {
                        panel.attach_reserved_session(
                            &chat_id,
                            tab,
                            run.terminal,
                            target.clone(),
                            cx,
                        )
                    });
                    if !attached {
                        let _ = engine
                            .client()
                            .call(
                                methods::CLOSE_TERMINAL,
                                project_action_params(
                                    serde_json::json!({ "terminalId": terminal_id }),
                                    &target,
                                ),
                            )
                            .await;
                    }
                    this.update(cx, |shell, cx| {
                        shell.update_settings(cx, move |settings| {
                            settings
                                .last_project_action_by_space_id
                                .insert(key.space_id.clone(), action_id.clone());
                        });
                        cx.notify();
                    })
                    .ok();
                }
                Err(err) => {
                    let message = err.to_string();
                    panel.update(cx, |panel, cx| {
                        panel.fail_reserved_tab(&chat_id, tab, &message, cx)
                    });
                    this.update(cx, |shell, cx| {
                        shell.chat.project_actions.mark_unavailable(&key, message);
                        cx.notify();
                    })
                    .ok();
                }
            }
        })
        .detach();
    }

    pub(super) fn render_project_action_overlay(
        &mut self,
        viewport: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.chat.project_actions.editor.is_none() {
            return self.render_project_environment_overlay(viewport, window, cx);
        }
        let teardown_supported = self
            .chat
            .project_actions
            .active_snapshot()
            .is_some_and(|snapshot| snapshot.environment.is_some());
        let editor = self.chat.project_actions.editor.as_mut()?;
        if std::mem::take(&mut editor.focus_pending) {
            window.focus(&editor.name.focus_handle(cx), cx);
        }
        let theme = Theme::of(cx).clone();
        if editor.confirm_delete {
            let name = editor.name.read(cx).text().trim().to_string();
            let card = popover::dialog_card(&theme)
                .child(popover::dialog_title(&theme, "Delete action?"))
                .child(div().mt(px(6.0)).child(popover::dialog_body(
                    &theme,
                    format!("“{name}” will be permanently deleted."),
                )))
                .child(
                    popover::dialog_footer(&theme)
                        .child(
                            popover::btn_ghost(
                                &theme,
                                &tr(cx, msg::common::cancel),
                                "action-delete-cancel",
                            )
                            .id("action-delete-cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(editor) = this.chat.project_actions.editor.as_mut() {
                                    editor.confirm_delete = false;
                                }
                                cx.notify();
                            })),
                        )
                        .child(
                            popover::btn_danger(&theme, "Delete")
                                .id("action-delete-confirm")
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.delete_project_action(cx)),
                                ),
                        ),
                )
                .into_any_element();
            return Some(popover::modal("project-action-delete", viewport, card));
        }

        let name = editor.name.clone();
        let command = editor.command.clone();
        let selected_icon = editor.icon;
        let setup = editor.run_on_worktree_create;
        let teardown = editor.run_on_worktree_remove;
        let editing = editor.action_id.is_some();
        let saving = editor.saving;
        let error = editor.error.clone();
        let title = if editing { "Edit action" } else { "Add action" };
        let mut card = popover::dialog_card(&theme)
            .w(px(440.0))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.chat.project_actions.editor = None;
                    cx.notify();
                }
            }))
            .child(popover::dialog_title(&theme, title))
            .child(action_field_label(&theme, "Name"))
            .child(popover::dialog_field(name.into_any_element()))
            .child(action_field_label(&theme, "Command"))
            .child(
                popover::dialog_field(
                    div()
                        .h(px(88.0))
                        .overflow_hidden()
                        .child(command)
                        .into_any_element(),
                )
                .font_family(theme.font_mono.clone()),
            )
            .child(action_field_label(&theme, "Icon"));
        let mut icon_row = div().flex().flex_row().gap(px(6.0));
        for (kind, label) in ACTION_ICONS {
            icon_row = icon_row.child(
                div()
                    .id(SharedString::from(format!("action-icon-{label}")))
                    .size(px(34.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(7.0))
                    .border_1()
                    .border_color(if kind == selected_icon {
                        theme.text_muted
                    } else {
                        theme.border
                    })
                    .bg(if kind == selected_icon {
                        crate::theme::ink(0.10)
                    } else {
                        crate::theme::ink(0.03)
                    })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(editor) = this.chat.project_actions.editor.as_mut() {
                            editor.icon = kind;
                        }
                        cx.notify();
                    }))
                    .child(
                        icon(action_icon(kind))
                            .size(px(16.0))
                            .text_color(theme.text_muted),
                    ),
            );
        }
        card = card
            .child(icon_row)
            .child(
                action_toggle(
                    &theme,
                    "action-setup-toggle",
                    setup,
                    "Run automatically on worktree creation",
                )
                .mt(px(14.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(editor) = this.chat.project_actions.editor.as_mut() {
                        editor.run_on_worktree_create = !editor.run_on_worktree_create;
                        editor.run_on_worktree_remove = false;
                    }
                    cx.notify();
                })),
            )
            // An older host would drop the choice without a word.
            .when(teardown_supported, |card| {
                card.child(
                    action_toggle(
                        &theme,
                        "action-teardown-toggle",
                        teardown,
                        tr(cx, msg::native::run_automatically_on_worktree_removal),
                    )
                    .mt(px(10.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(editor) = this.chat.project_actions.editor.as_mut() {
                            editor.run_on_worktree_remove = !editor.run_on_worktree_remove;
                            editor.run_on_worktree_create = false;
                        }
                        cx.notify();
                    })),
                )
            })
            .when_some(error, |card, error| {
                card.child(
                    div()
                        .mt(px(10.0))
                        .text_size(px(12.0))
                        .text_color(theme.danger)
                        .child(SharedString::from(error)),
                )
            })
            .child(
                popover::dialog_footer(&theme)
                    .justify_between()
                    .child(div().when(editing, |el| {
                        el.child(
                            popover::btn_ghost(
                                &theme,
                                &tr(cx, msg::native::delete_action),
                                "action-delete",
                            )
                            .id("action-delete")
                            .text_color(theme.danger)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(editor) = this.chat.project_actions.editor.as_mut() {
                                    editor.confirm_delete = true;
                                }
                                cx.notify();
                            })),
                        )
                    }))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.0))
                            .child(
                                popover::btn_ghost(
                                    &theme,
                                    &tr(cx, msg::common::cancel),
                                    "action-cancel",
                                )
                                .id("action-cancel")
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.chat.project_actions.editor = None;
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                popover::btn_primary(
                                    &theme,
                                    if saving { "Saving…" } else { "Save action" },
                                )
                                .id("action-save")
                                .when(!saving, |button| {
                                    button.on_click(
                                        cx.listener(|this, _, _, cx| this.save_project_action(cx)),
                                    )
                                }),
                            ),
                    ),
            );
        Some(popover::modal(
            "project-action-editor",
            viewport,
            card.into_any_element(),
        ))
    }

    pub(super) fn open_project_environment(&mut self, cx: &mut Context<Self>) {
        let actions = &self.chat.project_actions;
        let (Some(key), Some(settings)) = (
            actions.active.clone(),
            actions
                .active_snapshot()
                .and_then(|snapshot| snapshot.environment.clone()),
        ) else {
            return;
        };
        let ports = cx.new(|cx| ComposerInput::new("0", cx));
        ports.update(cx, |input, cx| {
            input.set_text(settings.environment.port_count.to_string(), cx)
        });
        let files = cx.new(|cx| ComposerInput::new(".env", cx));
        files.update(cx, |input, cx| {
            input.set_text(settings.environment.copy_files.join("\n"), cx)
        });
        self.chat.project_actions.environment = Some(ProjectEnvironmentEditor {
            key,
            ports,
            files,
            error: None,
            saving: false,
            focus_pending: true,
        });
        cx.notify();
    }

    /// Save the dialog, or go back to what `zuse.json` says.
    fn save_project_environment(&mut self, use_project_file: bool, cx: &mut Context<Self>) {
        let Some(context) = self.project_action_context(cx) else {
            return;
        };
        let engine = self.source().read(cx).engine().cloned();
        let Some(editor) = self.chat.project_actions.environment.as_mut() else {
            return;
        };
        if editor.saving {
            return;
        }
        let ports = editor.ports.read(cx).text().trim().parse::<u16>().ok();
        let problem = if context.key != editor.key {
            Some("The selected project changed")
        } else if engine.is_none() {
            Some("Engine not connected")
        } else if !use_project_file && ports.is_none_or(|count| count > 50) {
            Some("Ports must be a number from 0 to 50")
        } else {
            None
        };
        let (None, Some(engine)) = (problem, engine) else {
            editor.error = problem.map(str::to_string);
            cx.notify();
            return;
        };
        let environment = (!use_project_file).then(|| ProjectEnvironment {
            port_count: ports.unwrap_or_default(),
            copy_files: editor
                .files
                .read(cx)
                .text()
                .lines()
                .map(|path| path.trim().to_string())
                .filter(|path| !path.is_empty())
                .collect(),
        });
        editor.saving = true;
        editor.error = None;
        let params = project_action_params(
            serde_json::json!({
                "spaceId": context.key.space_id,
                "environment": environment,
            }),
            &context.target_device_id,
        );
        let key = context.key.clone();
        let mutation_generation = self.chat.project_actions.begin_mutation();
        self.chat.project_actions.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call_as::<ProjectActionsSnapshot>(methods::SET_PROJECT_ENVIRONMENT, params)
                .await;
            this.update(cx, |shell, cx| {
                let actions = &mut shell.chat.project_actions;
                if !actions.is_current_mutation(&key, mutation_generation) {
                    return;
                }
                match result {
                    Ok(snapshot) => {
                        actions
                            .cache
                            .insert(key.clone(), ProjectActionsStatus::Ready(snapshot));
                        actions.environment = None;
                    }
                    // Nothing was saved, and the actions still work: a refused
                    // path does not make the host unavailable.
                    Err(error) => {
                        if let Some(editor) = actions.environment.as_mut() {
                            editor.saving = false;
                            editor.error = Some(error.to_string());
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// What each new worktree of the project gets: ports and copied files.
    fn render_project_environment_overlay(
        &mut self,
        viewport: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let from_file = self
            .chat
            .project_actions
            .active_snapshot()
            .and_then(|snapshot| snapshot.environment.as_ref())
            .is_some_and(|settings| settings.saved && settings.in_project_file);
        let editor = self.chat.project_actions.environment.as_mut()?;
        if std::mem::take(&mut editor.focus_pending) {
            window.focus(&editor.ports.focus_handle(cx), cx);
        }
        let theme = Theme::of(cx).clone();
        let ports = editor.ports.clone();
        let files = editor.files.clone();
        let saving = editor.saving;
        let error = editor.error.clone();
        let card =
            popover::dialog_card(&theme)
                .w(px(440.0))
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" {
                        this.chat.project_actions.environment = None;
                        cx.notify();
                    }
                }))
                .child(popover::dialog_title(
                    &theme,
                    &tr(cx, msg::native::worktree_environment),
                ))
                .child(div().mt(px(6.0)).child(popover::dialog_body(
                    &theme,
                    tr(cx, msg::native::used_for_each_new_worktree_of_this_project),
                )))
                .child(action_field_label(
                    &theme,
                    &tr(cx, msg::native::ports_per_worktree),
                ))
                .child(popover::dialog_field(ports.into_any_element()))
                .child(action_field_label(
                    &theme,
                    &tr(cx, msg::native::files_to_copy),
                ))
                .child(
                    popover::dialog_field(
                        div()
                            .h(px(88.0))
                            .overflow_hidden()
                            .child(files)
                            .into_any_element(),
                    )
                    .font_family(theme.font_mono.clone()),
                )
                .child(
                    div()
                        .mt(px(5.0))
                        .text_size(crate::typography::text_xs())
                        .text_color(theme.text_muted)
                        .child(tr(
                            cx,
                            msg::native::one_path_per_line_only_files_git_ignores_are_copied,
                        )),
                )
                .when_some(error, |card, error| {
                    card.child(
                        div()
                            .mt(px(10.0))
                            .text_size(px(12.0))
                            .text_color(theme.danger)
                            .child(SharedString::from(error)),
                    )
                })
                .child(
                    popover::dialog_footer(&theme)
                        .justify_between()
                        .child(div().when(from_file && !saving, |el| {
                            el.child(
                                popover::btn_ghost(
                                    &theme,
                                    &tr(cx, msg::native::use_zuse_json),
                                    "environment-from-file",
                                )
                                .id("environment-from-file")
                                .on_click(cx.listener(
                                    |this, _, _, cx| this.save_project_environment(true, cx),
                                )),
                            )
                        }))
                        .child(
                            div()
                                .flex()
                                .gap(px(8.0))
                                .child(
                                    popover::btn_ghost(
                                        &theme,
                                        &tr(cx, msg::common::cancel),
                                        "environment-cancel",
                                    )
                                    .id("environment-cancel")
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.chat.project_actions.environment = None;
                                            cx.notify();
                                        },
                                    )),
                                )
                                .child(
                                    popover::btn_primary(
                                        &theme,
                                        &if saving {
                                            "Saving…".into()
                                        } else {
                                            tr(cx, msg::common::save)
                                        },
                                    )
                                    .id("environment-save")
                                    .when(!saving, |button| {
                                        button.on_click(cx.listener(|this, _, _, cx| {
                                            this.save_project_environment(false, cx)
                                        }))
                                    }),
                                ),
                        ),
                );
        Some(popover::modal(
            "project-environment",
            viewport,
            card.into_any_element(),
        ))
    }
}

/// A checkbox row of the action dialog.
fn action_toggle(
    theme: &Theme,
    id: &'static str,
    on: bool,
    label: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(9.0))
        .cursor_pointer()
        .child(
            div()
                .size(px(16.0))
                .rounded(px(4.0))
                .border_1()
                .border_color(if on { theme.text } else { theme.border })
                .bg(if on {
                    theme.text
                } else {
                    crate::theme::ink(0.03)
                })
                .when(on, |el| {
                    el.child(icon(icons::CHECK).size(px(12.0)).text_color(theme.on_solid))
                }),
        )
        .child(label.into())
}

/// One line on what became of the files a project copies into a new worktree.
fn copied_files(files: &[WorktreeFileCopy]) -> Option<String> {
    let skipped: Vec<_> = files
        .iter()
        .filter_map(|file| Some((&file.path, file.skipped.as_ref()?)))
        .collect();
    let copied = files.len() - skipped.len();
    let copied = match files.iter().find(|file| file.skipped.is_none()) {
        Some(file) if copied == 1 => Some(format!("Copied {}", file.path)),
        Some(_) => Some(format!("Copied {copied} files")),
        None => None,
    };
    let skipped = match skipped.as_slice() {
        [] => None,
        [(path, reason)] => Some(format!("Skipped {path}: {reason}")),
        many => Some(format!("Skipped {} files", many.len())),
    };
    let lines: Vec<String> = copied.into_iter().chain(skipped).collect();
    (!lines.is_empty()).then(|| lines.join(". "))
}

fn project_action_params(
    mut params: serde_json::Value,
    target_device_id: &Option<String>,
) -> serde_json::Value {
    if let (Some(target), Some(object)) = (target_device_id, params.as_object_mut()) {
        object.insert(
            "targetDeviceId".into(),
            serde_json::Value::String(target.clone()),
        );
    }
    params
}

fn action_field_label(theme: &Theme, label: &str) -> gpui::Div {
    div()
        .mt(px(12.0))
        .mb(px(5.0))
        .text_size(px(12.0))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(theme.text_muted)
        .child(SharedString::from(label.to_string()))
}

/// The window's calls into its chat area (see `Shell::with_chat`).
impl Shell {
    pub(super) fn render_project_action_overlay(
        &mut self,
        viewport: gpui::Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.with_chat(cx, |chat, cx| {
            chat.render_project_action_overlay(viewport, window, cx)
        })
    }
}
