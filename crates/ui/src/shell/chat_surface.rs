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
            zapper_pages: self.zapper_ui.tabs.open_tabs().to_vec(),
            linked_prs: self.linked_pr_snapshot(),
            cloud_first_chat: self.cloud_first_chat.clone(),
            recovery: Some(self.recovery.clone()),
            shortcut_focus: Some(self.shortcut_focus.clone()),
            pending_exit: self.pending_exit.is_some(),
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
                sidebar: !self.settings.sidebar_collapsed,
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
            shell.start_cloud_canvas(project, local_space, cx)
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

    pub(super) fn open_computer_canvas(
        &mut self,
        key: String,
        project: Option<String>,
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

    pub(super) fn show_in_zapper_panel(
        &mut self,
        page: zapper_panel::ZapperPage,
        cx: &mut Context<Self>,
    ) {
        self.defer_root(cx, move |shell, cx| shell.show_in_zapper_panel(page, cx));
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
    /// in the window's Zapper panel instead of the surface host.
    pub(super) fn zapper_hosts_surfaces(&self, cx: &App) -> bool {
        matches!(self.chrome.route, Route::Chat)
            && zappers::selected_zapper(self.state.read(cx)).is_some()
    }

    pub(super) fn zapper_page_for(
        &self,
        surface: RightSurface,
        cx: &App,
    ) -> Option<zapper_panel::ZapperPage> {
        if !self.zapper_hosts_surfaces(cx) {
            return None;
        }
        match surface {
            RightSurface::Subagent(id) => Some(zapper_panel::ZapperPage::Subagent(id)),
            RightSurface::Diff(id) => Some(zapper_panel::ZapperPage::Diff(id)),
            _ => None,
        }
    }

    /// The review diff open in the window's Zapper panel, if any.
    pub(super) fn zapper_review_page(&self, cx: &App) -> Option<u64> {
        self.chrome.zapper_pages.iter().find_map(|page| match page {
            zapper_panel::ZapperPage::Diff(id) => self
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
        self.state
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

    pub(super) fn main_takeover_active(&self, cx: &App) -> bool {
        self.chat_surface.read(cx).main_takeover_active()
    }

    pub(super) fn note_session_info_press(&self, cx: &mut App) {
        self.chat_surface
            .update(cx, |chat, _| chat.note_session_info_press());
    }

    pub(super) fn recent_files(&self, chat_id: &str, cx: &App) -> Vec<String> {
        self.chat_surface
            .read(cx)
            .recent_files(chat_id)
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

    pub(super) fn session_info_reveal(&self, has_selection: bool, cx: &mut App) -> f32 {
        self.with_chat(cx, |chat, _| chat.session_info_reveal(has_selection))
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
