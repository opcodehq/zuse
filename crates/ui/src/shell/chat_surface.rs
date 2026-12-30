//! The window's side of a computer's chat area: what the chat area reads of
//! the window (`ChatChrome`), the window fit across the sidebar and the chat
//! area's columns, and the calls the window makes into the chat area.
use super::*;

impl Shell {
    /// What the chat area reads of this window right now.
    pub(super) fn chat_chrome(&self, cx: &App) -> std::rc::Rc<ChatChrome> {
        std::rc::Rc::new(ChatChrome {
            route: self.route,
            settings: self.settings.clone(),
            viewport_width: self.viewport_width,
            viewport_resized: self.viewport_resized,
            reduced_motion: self.reduced_motion,
            render_time: self.render_time,
            #[cfg(test)]
            test_time: self.test_time,
            pane_resize_dragging: self.pane_resize_dragging,
            pane_resize_active: self.pane_resize_active,
            sidebar_opened_at: self.sidebar_opened_at,
            sidebar_tween: self.sidebar_tween,
            sidebar_now: self.sidebar_now(cx),
            sidebar_target: self.sidebar_target(cx),
            gutter: self.workspace_gutter(),
            navigation_focus: self.navigation_focus.clone(),
            project_filter: self.computer_project_filter(
                &self.own_rows(),
                self.settings.space_filter.as_deref(),
                cx,
            ),
            filter_elsewhere: self.filtered_project_elsewhere(cx).is_some(),
            intern_pages: self.intern_ui.tabs.open_tabs().to_vec(),
            linked_prs: self.linked_pr_snapshot(),
            cloud_first_chat: self.cloud_first_chat.clone(),
            base_computer: self
                .cloud_billing_page
                .as_ref()
                .map(|page| page.read(cx).repository_panel().read(cx).base_computer())
                .or_else(|| self.fixture_base_computer.clone()),
            recovery: Some(self.recovery.clone()),
            shortcut_focus: Some(self.shortcut_focus.clone()),
            pending_exit: self.pending_exit.is_some(),
            viewport_height: self.viewport_height,
            sidebar_content_width: self.sidebar_content_width(cx),
            voice_orb: self.voice_composer_orb_for_chat(cx),
            frame: self.chat_frame,
            tab_row: Some(self.tab_row_pane.clone()),
        })
    }

    /// Hand this window's chrome to the chat area.
    pub(super) fn sync_chat_chrome(&self, cx: &mut App) {
        let chrome = self.chat_chrome(cx);
        self.chat_surface.update(cx, |chat, _| chat.chrome = chrome);
    }

    /// Call into this computer's chat area with this window's chrome.
    pub(super) fn with_chat<R>(
        &self,
        cx: &mut App,
        f: impl FnOnce(&mut ChatSurface, &mut Context<ChatSurface>) -> R,
    ) -> R {
        let chrome = self.chat_chrome(cx);
        self.chat_surface.update(cx, |chat, cx| {
            chat.chrome = chrome;
            f(chat, cx)
        })
    }

    /// Which columns the window has room for: this window's sidebar beside
    /// the chat area's columns. A closing column keeps its slot until its
    /// mask is gone.
    pub(super) fn horizontal_fit(&self, cx: &App) -> HorizontalPanelFit {
        self.window_fit(true, cx)
    }

    /// `closing: false` is the fit once every running close has landed.
    fn window_fit(&self, closing: bool, cx: &App) -> HorizontalPanelFit {
        if !matches!(self.route, Route::Chat) {
            return HorizontalPanelFit {
                sidebar: !self.list_hidden(),
                right: false,
                files: false,
                sidebar_limit: self.settings.sidebar_width,
            };
        }
        let (right, files, expanded) = self.chat_surface.read(cx).column_fit_inputs(closing);
        let sidebar_present = !self.settings.sidebar_collapsed
            || (closing
                && self
                    .sidebar_tween
                    .is_some_and(|tween| self.tween_active(Some(tween)) && tween.from > 0.5));
        let inputs: FitInputs = (
            self.viewport_width,
            self.settings.sidebar_width,
            (sidebar_present, self.sidebar_opened_at),
            right,
            files,
            expanded,
        );
        let memo = &self.fit_memo[usize::from(closing)];
        if let Some((memo, fit)) = memo.get()
            && memo == inputs
        {
            return fit;
        }
        let (viewport, sidebar_width, sidebar, right, files, expanded) = inputs;
        let fit = horizontal_panel_fit(viewport, sidebar_width, sidebar, right, files, expanded);
        memo.set(Some((inputs, fit)));
        fit
    }

    /// The sidebar's destination width in the window fit.
    pub(super) fn sidebar_target(&self, cx: &App) -> f32 {
        let fit = self.horizontal_fit(cx);
        if self.settings.sidebar_collapsed || !fit.sidebar {
            0.0
        } else {
            fit.sidebar_limit
        }
    }

    /// Width of the sidebar while the fit hides it mid-flight.
    pub(super) fn sidebar_exit_width(&self) -> Option<f32> {
        self.fit_exits[0]
            .filter(|(exit, _)| self.tween_active(Some(*exit)))
            .map(|(exit, _)| self.eval_tween(Some(exit), 0.0))
    }

    /// The width a fit-hidden sidebar keeps laying out at while it exits.
    pub(super) fn sidebar_exit_content(&self) -> Option<f32> {
        self.fit_exits[0]
            .filter(|(exit, _)| self.tween_active(Some(*exit)))
            .map(|(_, content)| content)
    }
}

impl ChatSurface {
    /// The chat area's columns as the window fit reads them.
    pub(super) fn column_fit_inputs(&self, closing: bool) -> ((bool, u64), (bool, u64), bool) {
        let panels = self.chat.panels.get(&self.chat.active_panel_key);
        let on_chat = !self.chat.active_chat.is_empty();
        let present = |open: bool, tween: Option<WidthTween>| {
            open || (closing
                && tween.is_some_and(|tween| self.tween_active(Some(tween)) && tween.from > 0.5))
        };
        (
            (
                on_chat && present(panels.changes_open, self.chat.right_tween),
                panels.changes_opened_at,
            ),
            (
                on_chat && present(panels.files_open, self.chat.files_tween),
                panels.files_opened_at,
            ),
            self.chat.right_pane_expanded,
        )
    }

    /// The sidebar's painted width beside this chat area this frame.
    pub(super) fn sidebar_now(&self) -> f32 {
        self.chrome.sidebar_now
    }

    pub(super) fn sidebar_target(&self) -> f32 {
        self.chrome.sidebar_target
    }

    pub(super) fn workspace_gutter(&self) -> f32 {
        self.chrome.gutter
    }
}

/// What a chat area asks of its window. Each runs on the window once the
/// chat area's update ends (`ChatSurface::defer_root`).
impl ChatSurface {
    pub(super) fn set_route(&mut self, route: Route, cx: &mut Context<Self>) {
        self.defer_root(cx, move |shell, cx| shell.set_route(route, cx));
    }

    pub(super) fn show_notice(
        &mut self,
        kind: crate::toast::ToastKind,
        message: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        let message = message.into();
        self.defer_root(cx, move |shell, cx| shell.show_notice(kind, message, cx));
    }

    pub(super) fn open_settings(&mut self, section: SettingsSection, cx: &mut Context<Self>) {
        self.defer_root(cx, move |shell, cx| shell.open_settings(section, cx));
    }

    pub(super) fn open_add_space(&mut self, cx: &mut Context<Self>) {
        self.defer_root(cx, |shell, cx| shell.open_add_space(cx));
    }

    pub(super) fn open_cloud_onboarding(
        &mut self,
        step: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let root = self.root.clone();
        window.defer(cx, move |window, cx| {
            root.update(cx, |shell, cx| {
                shell.open_cloud_onboarding(step, window, cx)
            })
            .ok();
        });
    }

    pub(super) fn open_plugins_page(&mut self, cx: &mut Context<Self>) {
        self.defer_root(cx, |shell, cx| shell.open_plugins_page(cx));
    }

    pub(super) fn open_skills_page(&mut self, cx: &mut Context<Self>) {
        self.defer_root(cx, |shell, cx| shell.open_skills_page(cx));
    }

    pub(super) fn toggle_right_pane(&mut self, cx: &mut Context<Self>) {
        self.defer_root(cx, |shell, cx| shell.toggle_right_pane(cx));
    }

    pub(super) fn set_voice_stage_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.defer_root(cx, move |shell, cx| shell.set_voice_stage_open(open, cx));
    }

    pub(super) fn start_automation_chat(
        &mut self,
        intent: automations::AgentIntent,
        cx: &mut Context<Self>,
    ) {
        self.defer_root(cx, move |shell, cx| shell.start_automation_chat(intent, cx));
    }

    pub(super) fn start_cloud_canvas(
        &mut self,
        project: serde_json::Value,
        local_space: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.defer_root(cx, move |shell, cx| {
            shell.start_cloud_canvas(project, local_space, cx);
        });
    }

    pub(super) fn open_new_cloud_session_in(
        &mut self,
        project: serde_json::Value,
        local_space: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.defer_root(cx, move |shell, cx| {
            shell.open_new_cloud_session_in(project, local_space, cx)
        });
    }

    /// A cloud chat's picker asked for a new chat on the account's own model.
    pub(super) fn open_new_chat_on_account(
        &mut self,
        chat: crate::pickers::NewChatOnAccount,
        cx: &mut Context<Self>,
    ) {
        self.defer_root(cx, move |shell, cx| {
            shell.open_new_chat_on_account(chat, cx)
        });
    }

    pub(super) fn open_computer_canvas(
        &mut self,
        key: String,
        project: crate::pickers::ComputerProject,
        from: Entity<crate::composer::Composer>,
        cx: &mut Context<Self>,
    ) {
        self.defer_root(cx, move |shell, cx| {
            shell.open_computer_canvas(key, project, from, cx)
        });
    }

    pub(super) fn open_cloud_workspace(&mut self, workspace: &str, cx: &mut Context<Self>) {
        let workspace = workspace.to_owned();
        self.defer_root(cx, move |shell, cx| {
            shell.open_cloud_workspace(&workspace, cx)
        });
    }

    pub(super) fn answer_intern_decision(
        &mut self,
        event: &crate::composer::InternDecisionAnswer,
        cx: &mut Context<Self>,
    ) {
        let event = event.clone();
        self.defer_root(cx, move |shell, cx| {
            let Some(intern) = shell.selected_intern(cx) else {
                return;
            };
            if intern.id != event.intern_id || !intern.decisions.contains(&event.decision) {
                return;
            }
            let mut decision = event.decision;
            if let Some(answer) = event.answer {
                decision.answer = Some(answer);
                shell.send_intern_command(
                    intern.id,
                    Some(intern.revision),
                    zuse_protocol::interns::InternAction::Decide { decision },
                    intern_forms::InternAfter::Stay,
                    cx,
                );
            } else if let Some(chat) = decision.worker_chat_id {
                shell.open_chat(chat, cx);
            }
        });
    }

    pub(super) fn show_in_intern_panel(
        &mut self,
        page: intern_panel::InternPage,
        cx: &mut Context<Self>,
    ) {
        self.defer_root(cx, move |shell, cx| shell.show_in_intern_panel(page, cx));
    }

    pub(super) fn reset_pull_request_pane(&mut self, cx: &mut Context<Self>) {
        self.defer_root(cx, |shell, _| shell.reset_pull_request_pane());
    }

    pub(super) fn finish_pane_resize(&mut self, kind: PaneResizeKind, cx: &mut Context<Self>) {
        self.defer_root(cx, move |shell, cx| shell.finish_pane_resize(kind, cx));
    }

    pub(super) fn cancel_sidebar_session_transfer(&mut self, cx: &mut Context<Self>) {
        self.defer_root(cx, |shell, cx| shell.cancel_sidebar_session_transfer(cx));
    }

    pub(super) fn remember_sidebar_change(
        &mut self,
        change: sidebar_undo::Change,
        message: &'static str,
        cx: &mut Context<Self>,
    ) {
        self.defer_root(cx, move |shell, cx| {
            let on = shell.own_rows();
            shell.remember_sidebar_change(&on, change, message, cx)
        });
    }

    pub(super) fn open_chat_pull_request(
        &mut self,
        url: String,
        device: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let root = self.root.clone();
        window.defer(cx, move |window, cx| {
            root.update(cx, |shell, cx| {
                shell.open_chat_pull_request(url, device, window, cx)
            })
            .ok();
        });
    }

    pub(super) fn set_files_word_wrap(
        &mut self,
        word_wrap: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let root = self.root.clone();
        window.defer(cx, move |window, cx| {
            root.update(cx, |shell, cx| {
                shell.set_files_word_wrap(word_wrap, window, cx)
            })
            .ok();
        });
    }

    /// Change this window's saved settings: at once in what this chat area
    /// reads, and on the window, which saves them.
    pub(super) fn update_settings(
        &mut self,
        cx: &mut Context<Self>,
        change: impl Fn(&mut UiSettings) + 'static,
    ) {
        change(&mut std::rc::Rc::make_mut(&mut self.chrome).settings);
        self.defer_root(cx, move |shell, cx| {
            change(&mut shell.settings);
            shell.schedule_save(cx);
        });
    }

    pub(super) fn capture_navigation_focus(
        &mut self,
        right: bool,
        tabs: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Only from this chat area's own listeners: the window is not
        // updating then.
        self.root
            .update(cx, |shell, cx| {
                shell.capture_navigation_focus(right, tabs, window, cx)
            })
            .ok();
    }

    pub(super) fn set_right_was_focused(&mut self, focused: bool, cx: &mut Context<Self>) {
        std::rc::Rc::make_mut(&mut self.chrome)
            .navigation_focus
            .right_was_focused = focused;
        self.defer_root(cx, move |shell, _| {
            shell.navigation_focus.right_was_focused = focused
        });
    }

    pub(super) fn close_command_palette(&mut self, cx: &mut Context<Self>) {
        self.defer_root(cx, |shell, _| shell.command_palette = None);
    }

    /// Whether a coordinator chat is in front: its subagents and diffs open
    /// in the window's Intern panel instead of the surface host.
    pub(super) fn intern_hosts_surfaces(&self, cx: &App) -> bool {
        matches!(self.chrome.route, Route::Chat)
            && self.local_state.read(cx).interns_enabled(cx)
            && interns::selected_intern(self.conversation_state(cx).read(cx)).is_some()
    }

    pub(super) fn intern_page_for(
        &self,
        surface: RightSurface,
        cx: &App,
    ) -> Option<intern_panel::InternPage> {
        if !self.intern_hosts_surfaces(cx) {
            return None;
        }
        match surface {
            RightSurface::Subagent(id) => Some(intern_panel::InternPage::Subagent(id)),
            RightSurface::Diff(id) => Some(intern_panel::InternPage::Diff(id)),
            _ => None,
        }
    }

    /// The review diff open in the window's Intern panel, if any.
    pub(super) fn intern_review_page(&self, cx: &App) -> Option<u64> {
        self.chrome.intern_pages.iter().find_map(|page| match page {
            intern_panel::InternPage::Diff(id) => self
                .chat
                .diffs
                .get(id)
                .filter(|changes| changes.read(cx).is_review())
                .map(|_| *id),
            _ => None,
        })
    }

    pub(super) fn desktop_event(
        &self,
        event: zuse_analytics::desktop::Event,
        cx: &mut Context<Self>,
    ) {
        self.source()
            .update(cx, |state, cx| state.record_desktop_events(vec![event], cx));
    }
}

/// The window's calls into its chat area that read it without a context of
/// their own, or need one the generated forwarders do not take.
impl Shell {
    pub(super) fn chat_pull_requests_available(&self, cx: &App) -> bool {
        self.chat_surface.read(cx).chat_pull_requests_available()
    }

    pub(super) fn clear_panel_transitions(&self, cx: &mut App) {
        self.chat_surface
            .update(cx, |chat, _| chat.clear_panel_transitions());
    }

    pub(super) fn note_session_info_press(&self, cx: &mut App) {
        self.chat_surface
            .update(cx, |chat, _| chat.note_session_info_press());
    }

    pub(super) fn recent_files(&self, chat_id: &str, cx: &App) -> Vec<String> {
        self.chat_surface
            .read(cx)
            .recent_files(chat_id, cx)
            .cloned()
            .collect()
    }

    pub(super) fn resplit_panels(
        &self,
        before: panel_layout::PaintedPanels,
        skip: Option<AuxiliaryPanel>,
        cx: &mut App,
    ) {
        self.with_chat(cx, |chat, cx| chat.resplit_panels(before, skip, cx));
    }

    pub(super) fn retains_cloud_canvas(&self, key: &str, cx: &App) -> bool {
        self.chat_surface.read(cx).retains_cloud_canvas(key)
    }

    pub(super) fn right_content_width(&self, target: f32, cx: &App) -> f32 {
        self.chat_surface.read(cx).right_content_width(target)
    }

    pub(super) fn select_main_file_tab(&self, panel_key: &str, id: u64, cx: &mut App) {
        self.with_chat(cx, |chat, cx| chat.select_main_file_tab(panel_key, id, cx));
    }

    pub(super) fn session_info_visible(&self, cx: &App) -> bool {
        self.chat_surface.read(cx).session_info_visible()
    }

    pub(super) fn shortcut_conversation(
        &self,
        window: &Window,
        cx: &App,
    ) -> (Entity<AppState>, Entity<Transcript>, Entity<Composer>) {
        self.chat_surface.read(cx).shortcut_conversation(window, cx)
    }

    pub(super) fn stoppable_background_tasks(
        &self,
        tasks: &[zuse_protocol::BackgroundTask],
        cx: &App,
    ) -> Vec<String> {
        self.chat_surface.read(cx).stoppable_background_tasks(tasks)
    }

    pub(super) fn record_panel_open(&self, panel: AuxiliaryPanel, key: &str, cx: &mut App) {
        let key = key.to_owned();
        self.with_chat(cx, |chat, cx| chat.record_panel_open(panel, &key, cx));
    }
}

impl Shell {
    pub(super) fn all_file_edits_flushed(&self, cx: &App) -> bool {
        self.chat_surface.read(cx).all_file_edits_flushed(cx)
    }
}

/// The chat area's column widths this frame.
#[derive(Clone, Copy)]
pub(super) struct ChatColumns {
    main_content: f32,
    transcript: f32,
    /// The composer is handing off between column widths.
    panel_handoff: bool,
    main_takeover: bool,
}

impl ChatSurface {
    /// Lay the chat's columns out for this frame: the main column's width
    /// beside the right column, and the transcript's rail and clearance.
    /// Runs on every route so the composer's column never jumps on return.
    pub(super) fn layout_columns(&mut self, cx: &mut Context<Self>) -> ChatColumns {
        let on_chat = matches!(self.chrome.route, Route::Chat);
        let right_target_width = self
            .chrome
            .frame
            .right_override
            .unwrap_or_else(|| self.right_visible_width(cx));
        let main_target_width = self.main_target_width(right_target_width, cx);
        let has_selection = self.source().read(cx).selected_chat.is_some();
        // Navigation can change either edge: Files and responsive sidebar
        // fitting matter just as much as the right surface.
        let panel_key = self.panel_key(cx);
        self.chat
            .composer_dock
            .borrow_mut()
            .observe_conversation(&panel_key);
        let panel_handoff = self.chat.composer_dock.borrow_mut().observe_column(
            has_selection,
            (self.sidebar_now(), main_target_width),
            on_chat && !self.chrome.reduced_motion,
            self.chrome
                .render_time
                .unwrap_or_else(std::time::Instant::now),
        );
        if panel_handoff {
            self.motion_active.set(true);
        }
        let main_takeover = self.main_takeover_active();
        let main_content_width = self.main_content_width(main_target_width, cx);
        let transcript_width = self.chat.composer_dock.borrow_mut().transcript_width(
            main_content_width,
            has_selection,
            panel_handoff,
        );
        let main_width = (transcript_width - 10.0).max(0.0);
        // Clearance excludes the terminal dock: the transcript viewport ends
        // at the dock's top (see the underlay in `render_chat_main`), so only
        // the chrome above it overlaps.
        let term_h = self.chat.terminal_geometry.get().height;
        let stack_h = (self.chat.bottom_stack.get() - term_h).max(0.0);
        // The same answer that draws the composer (`render_chat_main`).
        let expected_has_composer =
            self.shows_session_composer(cx) && self.source().read(cx).selected_chat.is_some();
        let bottom_stack_ready = bottom_stack_measurement_matches(
            self.chat.bottom_stack_has_composer.get(),
            expected_has_composer,
        );
        self.chat.transcript().clone().update(cx, |t, cx| {
            t.set_rail_enabled(rail::rail_visible(main_width), cx);
            if bottom_stack_ready && expected_has_composer {
                t.set_bottom_clearance(stack_h, cx);
            }
        });
        ChatColumns {
            main_content: main_content_width,
            transcript: transcript_width,
            panel_handoff,
            main_takeover,
        }
    }

    /// The right pane's resize seam. The window keeps the drag state and
    /// the saved widths, so each press and release goes to it.
    fn right_resize_handle(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let kind = PaneResizeKind::Right;
        let id = "right-pane-resize";
        let fade_key = format!("pane-resize-{id}");
        let release_key = fade_key.clone();
        let release_out_key = fade_key;
        pane_resize_handle(
            id,
            || RightPaneResize,
            (
                self.chrome.pane_resize_active == Some(kind),
                self.chrome.pane_resize_dragging == Some(kind),
            ),
            cx,
        )
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                let chrome = std::rc::Rc::make_mut(&mut this.chrome);
                chrome.pane_resize_dragging = Some(kind);
                chrome.pane_resize_active = Some(kind);
                this.defer_root(cx, move |shell, cx| {
                    shell.pane_resize_dragging = Some(kind);
                    shell.pane_resize_active = Some(kind);
                    cx.notify();
                });
            }),
        )
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseUpEvent, window, cx| {
                let double = event.click_count == 2;
                this.defer_root(cx, move |shell, cx| {
                    if double {
                        shell.reset_panel_widths(kind, cx);
                        shell.schedule_save(cx);
                        cx.notify();
                    }
                    shell.finish_pane_resize(kind, cx);
                });
                motion::set_hover(&release_key, false, this.chrome.reduced_motion);
                window.refresh();
            }),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(move |this, _, window, cx| {
                this.finish_pane_resize(kind, cx);
                motion::set_hover(&release_out_key, false, this.chrome.reduced_motion);
                window.refresh();
            }),
        )
    }
}

/// The conversation column's card around a page: the chat's main column or
/// one of the window's own pages. `tab_row` is the conversation tab row.
pub(super) fn conversation_card(
    main: AnyElement,
    tab_row: Option<AnyElement>,
    chrome: (f32, f32, ChatFrame),
    cx: &App,
) -> AnyElement {
    let (gutter, sidebar_content_width, frame) = chrome;
    let theme = Theme::of(cx);
    // The start canvas keeps the same inset rounded card as an established
    // chat; its artwork rounds to fit inside it.
    let squircle = gutter > 0. && canvas_squircle(theme);
    div()
        .id("conversation-column")
        .debug_selector(|| "conversation-column".into())
        .flex_1()
        .min_w_0()
        .relative()
        .flex()
        .flex_row()
        .overflow_hidden()
        .opacity(frame.under_stage)
        .when(gutter > 0. && !squircle, |view| {
            view.rounded(px(zuse_viewport::workspace_style::RADIUS))
                .bg(theme.panel_bg())
                .border_1()
                .border_color(crate::theme::hairline(0.05))
        })
        // Square underneath; the overlay added last carves the corners and
        // draws the hairline.
        .when(squircle, |view| view.bg(theme.panel_bg()))
        // Flush, the conversation still reads as its own panel: the content
        // tone against the translucent sidebar, parted by one hairline.
        .when(gutter <= 0., |view| {
            view.bg(theme.panel_bg())
                .when(sidebar_content_width > 0., |view| {
                    view.border_l_1().border_color(crate::theme::hairline(0.06))
                })
        })
        .when(tab_row.is_some(), |column| {
            column.pt(px(top_bar::CONVERSATION_TAB_ROW_HEIGHT))
        })
        .child(main)
        .children(tab_row)
        .when(frame.accepts_drops, |column| {
            column.child(Shell::chat_attachment_overlay(theme, gutter > 0.))
        })
        // Last, over everything in the card, including the artwork: the
        // window's own tone fills past the curve.
        .when(squircle, |column| {
            column.child(crate::squircle::corners(
                zuse_viewport::workspace_style::RADIUS,
                theme.glass(),
                Some(crate::theme::hairline(0.05)),
            ))
        })
        .into_any_element()
}

/// The main column beside the sidebar seam, inset by the workspace gutter.
pub(super) fn main_column(card: AnyElement, gutter: f32) -> gpui::Div {
    div()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .flex_col()
        .py(px(gutter))
        .pr(px(gutter))
        .child(card)
}

/// The right column: the pane and its resize seam, which straddles the
/// pane's left edge outside its overflow-hidden width container. The seam
/// paints after the page so page input cannot occlude its inner half.
pub(super) fn right_column(
    right: AnyElement,
    handle: Option<AnyElement>,
    under_stage: f32,
) -> gpui::Div {
    let seam: AnyElement = if let Some(handle) = handle {
        div()
            .w(px(0.0))
            .h_full()
            .flex_none()
            .absolute()
            .left_0()
            .top_0()
            .child(handle)
            .into_any_element()
    } else {
        Empty.into_any_element()
    };
    div()
        .h_full()
        .flex_none()
        .relative()
        .opacity(under_stage)
        .child(div().h_full().flex().flex_row().child(right))
        .child(seam)
}

/// A chat area lays out its main column and, unless the window holds that
/// column itself, its right pane. The window draws the sidebar, titlebar,
/// overlays and voice stage around it.
impl Render for ChatSurface {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = self.chrome.frame;
        let gutter = self.workspace_gutter();
        let columns = self.layout_columns(cx);
        // A commit-diff or file tab stands in for the conversation.
        let main = match self.active_main_tab(cx) {
            Some(main_tabs::MainTab::Diff(id)) => self.render_main_diff(id, cx),
            Some(main_tabs::MainTab::File(id)) => self.render_main_file(id, cx),
            None => self.render_chat_main(window, columns.main_content, columns.transcript, cx),
        };
        let main = if columns.main_takeover {
            div()
                .h_full()
                .w(px(columns.main_content))
                .flex_none()
                .flex()
                .child(main)
                .into_any_element()
        } else {
            main
        };
        let tab_row = frame
            .tab_row
            .then(|| self.chrome.tab_row.clone())
            .flatten()
            .map(IntoElement::into_any_element);
        let card = conversation_card(
            main,
            tab_row,
            (gutter, self.chrome.sidebar_content_width, frame),
            cx,
        );
        let row = div()
            .size_full()
            .flex()
            .flex_row()
            .child(main_column(card, gutter));
        // The window draws the Intern panel or the pull request pane itself.
        let row = if frame.right_override.is_none() {
            // Takeover mode derives its width from the viewport, so a manual
            // drag handle would fight the expanded target.
            let right_handle = (self.right_pane_shown(cx)
                && !columns.panel_handoff
                && !self.chat.right_pane_expanded
                && !self.tween_active(self.chat.right_tween))
            .then(|| {
                // A forgiving transparent hit target centered on the seam;
                // the panel's 1px border remains the visual divider.
                self.right_resize_handle(cx)
                    .left(px(-PANE_RESIZE_HITBOX_HALF_WIDTH))
                    .into_any_element()
            });
            let right = self.render_right_pane(window, cx);
            row.child(right_column(right, right_handle, frame.under_stage))
        } else {
            row
        };
        // The window asks for frames before this view lays out; a tween this
        // view started this frame asks for its own.
        if self.motion_active.get() {
            window.request_animation_frame();
        }
        row
    }
}
