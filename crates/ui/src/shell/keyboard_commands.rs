//! Desktop commands retain separate chat, tab, panel and text-editing scopes.
use super::*;
use settings::keybindings::Command;

pub(super) fn bind(cx: &mut App, keymap: &KeymapConfig) {
    for rule in keymap.desktop_bindings() {
        if rule.key.is_empty() {
            continue;
        }
        let combo = platform_combo(&rule.key);
        if parse_keystroke(&combo).is_err() {
            continue;
        }
        let command = rule.command;
        // Composer/editor rules are scoped by their focused input, as in Electron.
        if command.context().is_none()
            && rule
                .when
                .as_deref()
                .is_some_and(|when| !settings::keybindings::evaluate_when(when).unwrap_or(false))
        {
            continue;
        }
        let customized = keymap.desktop.contains_key(&command)
            || keymap
                .desktop_rules
                .iter()
                .any(|rule| rule.command == command);
        let context = command.context();
        let binding = match command {
            Command::ComposerSubmit if customized => {
                key_binding(cx, &combo, crate::composer::Submit, context)
            }
            Command::ComposerForceSubmit if customized => {
                key_binding(cx, &combo, crate::composer::ModifiedSubmit, context)
            }
            Command::ComposerNewline if customized => {
                key_binding(cx, &combo, crate::composer::Newline, context)
            }
            Command::ComposerSubmit | Command::ComposerForceSubmit | Command::ComposerNewline => {
                continue;
            }
            Command::ComposerPreviousMessage => {
                key_binding(cx, &combo, crate::composer::PreviousMessage, context)
            }
            Command::ComposerNextMessage => {
                key_binding(cx, &combo, crate::composer::NextMessage, context)
            }
            Command::ComposerQueueSubmit => {
                key_binding(cx, &combo, crate::composer::QueueSubmit, context)
            }
            Command::ComposerDeleteToStart => {
                key_binding(cx, &combo, crate::composer::DeleteToLineStart, context)
            }
            Command::ComposerDeleteToEnd => {
                key_binding(cx, &combo, crate::composer::DeleteToLineEnd, context)
            }
            Command::ComposerDeleteWord => {
                key_binding(cx, &combo, crate::composer::DeleteWordLeft, context)
            }
            Command::ComposerYank => key_binding(cx, &combo, crate::composer::Yank, context),
            Command::ComposerYankPop => key_binding(cx, &combo, crate::composer::YankPop, context),
            Command::ComposerStash => key_binding(cx, &combo, crate::composer::StashDraft, context),
            Command::ComposerSearchHistory => {
                key_binding(cx, &combo, crate::composer::SearchHistory, context)
            }
            Command::ComposerInterrupt => key_binding(
                cx,
                &combo,
                crate::composer::InterruptAgent {
                    double_press: rule.key == "escape",
                },
                context,
            ),
            Command::NewChat => key_binding(cx, &combo, NewSession, context),
            Command::OpenProject => key_binding(cx, &combo, AddSpacePalette, context),
            Command::Settings => key_binding(cx, &combo, OpenSettings, context),
            Command::ToggleLeftSidebar => key_binding(cx, &combo, ToggleSidebar, context),
            Command::ToggleRightSidebar => key_binding(cx, &combo, ToggleChanges, context),
            Command::ToggleTerminal => key_binding(cx, &combo, ToggleTerminal, context),
            Command::EditorSave => key_binding(cx, &combo, SaveFile, context),
            Command::OpenModelPicker => key_binding(cx, &combo, OpenModelPicker, context),
            _ => key_binding(cx, &combo, DesktopCommand(command), context),
        };
        cx.bind_keys([binding]);
    }
}

impl Shell {
    pub(super) fn desktop_command(
        &mut self,
        command: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let model_slot = match command {
            Command::SelectTab1 => Some(0),
            Command::SelectTab2 => Some(1),
            Command::SelectTab3 => Some(2),
            Command::SelectTab4 => Some(3),
            Command::SelectTab5 => Some(4),
            Command::SelectTab6 => Some(5),
            Command::SelectTab7 => Some(6),
            Command::SelectTab8 => Some(7),
            Command::SelectLastTab => Some(8),
            _ => None,
        };
        if let Some(slot) = model_slot {
            let pickers = self
                .open_side_chat_pickers(cx)
                .unwrap_or_else(|| self.conversation_composer(cx).read(cx).pickers().clone());
            if pickers.update(cx, |pickers, cx| pickers.jump_model_slot(slot, cx)) {
                return;
            }
        }
        let workspace = command.workspace_slot().is_some()
            || matches!(command, Command::NextWorkspace | Command::PrevWorkspace);
        if self.navigation_overlay_open(cx)
            && !workspace
            && !matches!(
                command,
                Command::Settings
                    | Command::SwitchWorkspace
                    | Command::OpenChatSwitcher
                    | Command::SearchFiles
                    | Command::ShowShortcuts
                    | Command::ToggleSensitiveText
            )
        {
            return;
        }
        match command {
            Command::SwitchWorkspace1
            | Command::SwitchWorkspace2
            | Command::SwitchWorkspace3
            | Command::SwitchWorkspace4
            | Command::SwitchWorkspace5
            | Command::SwitchWorkspace6
            | Command::SwitchWorkspace7
            | Command::SwitchWorkspace8
            | Command::SwitchWorkspace9 => {
                if let (Some(slot), Some(card)) = (command.workspace_slot(), &self.workspace_card) {
                    card.update(cx, |card, cx| card.select_slot(slot, cx));
                }
            }
            Command::NextWorkspace | Command::PrevWorkspace => {
                if let Some(card) = &self.workspace_card {
                    card.update(cx, |card, cx| {
                        card.step_workspace(command == Command::NextWorkspace, cx)
                    });
                }
            }
            Command::NewChat => self.open_new_session(None, cx),
            Command::NewChatWithoutProject => {
                self.open_new_session(None, cx);
                self.state
                    .update(cx, |state, cx| state.select_space(None, cx));
            }
            Command::OpenProject => window.dispatch_action(Box::new(AddSpacePalette), cx),
            Command::Settings => self.toggle_settings(cx),
            Command::SwitchWorkspace => {
                if let Some(card) = &self.workspace_card {
                    card.update(cx, |card, cx| {
                        card.toggle_switcher(cx);
                        card.focus_switcher(window, cx);
                    });
                }
                cx.notify();
            }
            Command::CloseTab => {
                if self.close_active_surface(window, cx) {
                    return;
                }
                if let Some(front) = self.front_strip(cx) {
                    self.close_strip_tab(&front.strip.selected, cx);
                }
            }
            Command::ToggleLeftSidebar => {
                if !matches!(self.route, Route::Settings(_)) {
                    self.toggle_sidebar(cx);
                }
            }
            Command::ToggleRightSidebar => window.dispatch_action(Box::new(ToggleChanges), cx),
            Command::ToggleTerminal => window.dispatch_action(Box::new(ToggleTerminal), cx),
            Command::FocusComposer => {
                self.activate_main_tab(None, cx);
                self.focus_composer(cx);
            }
            Command::NextChat | Command::PrevChat => {
                if self.pull_request_pane_open() && self.navigation_focus.in_right(window, cx) {
                    self.cycle_pull_request_tabs(command == Command::NextChat, window, cx);
                } else {
                    self.step_desktop_chat(command == Command::NextChat, cx);
                }
            }
            Command::NewTab => self.new_tab_for_active_context(window, cx),
            Command::NextTab | Command::PrevTab => {
                let Some(front) = self.front_strip(cx) else {
                    return;
                };
                let strip = front.strip;
                if let Some(target) = tabs::cycle_target(
                    &strip.open,
                    Some(strip.selected.as_str()),
                    command == Command::NextTab,
                ) {
                    self.select_strip_tab(&target, cx);
                }
            }
            Command::SelectTab1
            | Command::SelectTab2
            | Command::SelectTab3
            | Command::SelectTab4
            | Command::SelectTab5
            | Command::SelectTab6
            | Command::SelectTab7
            | Command::SelectTab8
            | Command::SelectLastTab => {
                let Some(front) = self.front_strip(cx) else {
                    return;
                };
                let rows = front.strip.open;
                let index = match command {
                    Command::SelectTab1 => 0,
                    Command::SelectTab2 => 1,
                    Command::SelectTab3 => 2,
                    Command::SelectTab4 => 3,
                    Command::SelectTab5 => 4,
                    Command::SelectTab6 => 5,
                    Command::SelectTab7 => 6,
                    Command::SelectTab8 => 7,
                    _ => rows.len().saturating_sub(1),
                };
                if let Some(id) = rows.get(index) {
                    self.select_strip_tab(id, cx);
                }
            }
            Command::NextPanel | Command::PrevPanel => {
                if !matches!(self.route, Route::Chat | Route::PullRequests) {
                    return;
                }
                if matches!(self.route, Route::Chat) && self.right_surface_rows(cx).is_empty() {
                    return;
                }
                if !self.right_pane_open(cx) {
                    self.toggle_right_pane(cx);
                }
                window.focus(&self.navigation_focus.right, cx);
                self.cycle_navigation(command == Command::NextPanel, window, cx);
            }
            Command::FocusNextPane | Command::FocusPrevPane => {
                let mut panes = Vec::new();
                if self.sidebar_now(cx) > 1. {
                    panes.push(0);
                }
                if matches!(self.route, Route::Chat) {
                    panes.push(1);
                    if self.active_main_tab(cx).is_none() {
                        panes.push(2);
                    }
                    if self.right_pane_open(cx) {
                        panes.push(3);
                    }
                }
                if panes.is_empty() {
                    return;
                }
                let current = if self.workspace_sidebar_focus.contains_focused(window, cx) {
                    0
                } else if self.navigation_focus.in_right(window, cx) {
                    3
                } else if self
                    .conversation_composer(cx)
                    .focus_handle(cx)
                    .contains_focused(window, cx)
                {
                    2
                } else if self.navigation_focus.main.contains_focused(window, cx) {
                    1
                } else {
                    4
                };
                let position = panes.iter().position(|pane| *pane == current);
                let forward = command == Command::FocusNextPane;
                let next = match (position, forward) {
                    (Some(at), true) => (at + 1) % panes.len(),
                    (Some(at), false) => (at + panes.len() - 1) % panes.len(),
                    (None, true) => 0,
                    (None, false) => panes.len() - 1,
                };
                self.conversation_composer(cx)
                    .update(cx, |composer, _| composer.focus_pending = false);
                match panes[next] {
                    0 => window.focus(&self.workspace_sidebar_focus, cx),
                    1 => window.focus(&self.navigation_focus.main, cx),
                    2 => self.focus_composer(cx),
                    _ => self.activate_right_surface(self.resolved_right_active(cx), window, cx),
                }
            }
            Command::OpenChatSwitcher | Command::SearchFiles => {
                self.toggle_command_palette(window, cx);
                let tab = if command == Command::SearchFiles {
                    command_palette::Tab::Files
                } else {
                    command_palette::Tab::Threads
                };
                self.select_palette_tab(tab, cx);
            }
            Command::ComposerTogglePlanMode => {
                self.conversation_composer(cx)
                    .update(cx, |composer, cx| composer.toggle_plan_mode(cx));
            }
            Command::ShowShortcuts => self.toggle_shortcuts_panel(cx),
            Command::ToggleSensitiveText => crate::sensitive_text::toggle(cx),
            Command::FindInChat => {
                if matches!(self.route, Route::Chat) {
                    self.shortcut_conversation(window, cx)
                        .1
                        .update(cx, |transcript, cx| transcript.open_find(window, cx));
                }
            }
            Command::OpenModelPicker => window.dispatch_action(Box::new(OpenModelPicker), cx),
            Command::CycleReasoningEffort | Command::ToggleFastMode => {
                if matches!(self.route, Route::Chat) {
                    let composer = self.shortcut_conversation(window, cx).2;
                    let pickers = composer.read(cx).pickers().clone();
                    pickers.update(cx, |pickers, cx| {
                        if command == Command::CycleReasoningEffort {
                            pickers.cycle_reasoning_effort(cx)
                        } else {
                            pickers.toggle_fast_mode(cx)
                        }
                    });
                }
            }
            Command::ToggleToolDetails => {
                if matches!(self.route, Route::Chat) {
                    self.shortcut_conversation(window, cx)
                        .1
                        .update(cx, |transcript, cx| transcript.toggle_all_tool_details(cx));
                }
            }
            Command::ToggleTaskList => {
                if matches!(self.route, Route::Chat) {
                    self.shortcut_conversation(window, cx)
                        .2
                        .update(cx, |composer, cx| composer.toggle_task_list(cx));
                }
            }
            Command::StopBackgroundTasks => self.stop_background_tasks_shortcut(window, cx),
            Command::EditorAnnotate => {
                let file = self
                    .active_main_file(cx)
                    .and_then(|id| self.chat(cx).file_surfaces.get(&id).cloned())
                    .or_else(|| match self.resolved_right_active(cx) {
                        RightSurface::File(id) => self.chat(cx).file_surfaces.get(&id).cloned(),
                        _ => None,
                    });
                if let Some(file) = file {
                    file.update(cx, |file, cx| file.annotate_selection(window, cx));
                }
            }
            // These are bound directly to the focused input's action.
            Command::ComposerSubmit
            | Command::ComposerNewline
            | Command::ComposerForceSubmit
            | Command::ComposerPreviousMessage
            | Command::ComposerNextMessage
            | Command::ComposerQueueSubmit
            | Command::ComposerDeleteToStart
            | Command::ComposerDeleteToEnd
            | Command::ComposerDeleteWord
            | Command::ComposerInterrupt
            | Command::ComposerYank
            | Command::ComposerYankPop
            | Command::ComposerStash
            | Command::ComposerSearchHistory
            | Command::EditorSave => {}
        }
    }

    fn step_desktop_chat(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.navigate_computer_chat(forward, None, cx) {
            return;
        }
        let state = self.state.read(cx);
        let selected = state.selected_chat_row();
        let root = selected.map(|chat| chat.thread_id().to_owned());
        let space = selected
            .and_then(|chat| chat.space_id.clone())
            .or_else(|| state.selected_space.clone());
        let order: Vec<String> = self
            .sidebar_visible_order(&self.own_rows(), cx)
            .into_iter()
            .filter_map(|row| row.chat().map(str::to_owned))
            .filter(|id| {
                state
                    .chats
                    .iter()
                    .any(|chat| chat.id == *id && chat.space_id == space)
            })
            .collect();
        if let Some(target) = tabs::cycle_target(&order, root.as_deref(), forward) {
            self.open_chat(target, cx);
        }
    }
}
