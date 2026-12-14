//! Conversation tabs share a thread checkout and retain independent agent sessions.
use super::*;
use crate::localization::message as tr;
use crate::settings::composer::NewChatDestination;
use zuse_i18n::messages as msg;

const RIGHT_PANE_HEADER_CONTROLS_MIN_WIDTH: f32 = 8.0 + 4.0 + 4.0 + 28.0;

/// The widest a titlebar tab grows. Below it every tab ends where its title
/// does, as the side pane's tabs do, so short titles leave no empty space.
const CONVERSATION_TAB_WIDTH: f32 = 172.0;

pub(super) fn active_tab_text_color(theme: &Theme) -> gpui::Hsla {
    crate::theme::mix(theme.text, theme.text_muted, 0.3)
}

/// The chip every conversation, file and diff tab in the titlebar strip
/// shares.
pub(super) fn conversation_tab_chip(
    id: SharedString,
    title: SharedString,
    active: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    crate::surface_chrome::workspace_tab(id, active, theme)
        .role(gpui::Role::Tab)
        .aria_label(title)
        .aria_selected(active)
        .cursor_pointer()
        .flex_none()
        .max_w(px(CONVERSATION_TAB_WIDTH))
        .h(px(crate::surface_chrome::TAB_CHIP_HEIGHT))
        .px(px(12.))
        .flex()
        .items_center()
        .gap(px(8.))
        .text_size(crate::typography::text_md())
        .when(active, |d| {
            d.text_color(active_tab_text_color(theme))
                .font_weight(gpui::FontWeight::MEDIUM)
        })
        .when(!active, |d| d.text_color(theme.text_muted))
}

/// A [`conversation_tab_chip`]'s title, sized to its text rather than
/// stretched, so the chip ends with its name and fades only at the cap.
pub(super) fn fitted_tab_title(id: impl Into<SharedString>, title: impl IntoElement) -> gpui::Div {
    div()
        .min_w_0()
        .flex()
        .child(super::sidebar_faded_label(id.into(), false, title))
}

/// The × every closable tab shares, revealing its space on hover.
/// Dirty tabs keep the slot visible for their unsaved indicator.
pub(super) fn tab_close_button(
    id: SharedString,
    label: &'static str,
    dirty: bool,
    group: SharedString,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(label)
        .h(px(16.))
        .w(px(if dirty { 16. } else { 0. }))
        .overflow_hidden()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .group_hover(group, |d| d.w(px(16.)))
        .hover(|d| d.bg(theme.muted_fill()))
        .child(
            icon(icons::CLOSE)
                .size(px(10.))
                .text_color(theme.text_muted),
        )
}

fn conversation_tab_title(title: Option<&str>) -> &str {
    title.unwrap_or("New chat")
}

/// The chat one step from `selected` in the sidebar `order`, wrapping at both
/// ends. Pure.
///
/// With nothing selected — the new-session canvas — cycling enters the list at
/// the end it would have wrapped to: the first row going forward, the last
/// going back. A selection that has since left the list (archived from another
/// device mid-cycle) is treated the same way rather than dead-ending.
pub(super) fn cycle_target<T: Clone + PartialEq<S>, S: ?Sized>(
    order: &[T],
    selected: Option<&S>,
    forward: bool,
) -> Option<T> {
    if order.is_empty() {
        return None;
    }
    let at = selected.and_then(|id| order.iter().position(|c| c == id));
    let next = match (at, forward) {
        (Some(at), true) => (at + 1) % order.len(),
        (Some(at), false) => (at + order.len() - 1) % order.len(),
        (None, true) => 0,
        (None, false) => order.len() - 1,
    };
    Some(order[next].clone())
}

pub(super) fn right_pane_expand_icon(expanded: bool) -> &'static str {
    if expanded {
        icons::COLLAPSE_ARROWS
    } else {
        icons::EXPAND_ARROWS
    }
}

struct PanelTitlebarWidths {
    surface_reveal: f32,
    files_controls: f32,
}

pub(super) struct TitlebarTrailing {
    fit: HorizontalPanelFit,
    pub(super) right_pane_visible: bool,
    pub(super) takeover: bool,
    row_left: f32,
    row_gap: f32,
    right_pad: f32,
    widths: PanelTitlebarWidths,
    content_width: f32,
}

/// The fixed right-edge anchor: the 28px pane toggle. Files opens from the
/// pane's launcher list (and its shortcut), not from a titlebar button.
const PANEL_TOGGLE_SLOTS: f32 = 28.0;

fn panel_titlebar_widths(
    surfaces_visible: f32,
    files_visible: f32,
    available: f32,
    right_pad: f32,
) -> PanelTitlebarWidths {
    // Caption controls occupy the far-right panel first. Subtract their
    // clearance once across the combined header, then split it at Files.
    // The explorer and pane toggles keep their slots even when closed.
    let files_controls = (files_visible - right_pad).max(PANEL_TOGGLE_SLOTS);
    let surfaces = surfaces_visible + files_visible - right_pad - files_controls;
    PanelTitlebarWidths {
        surface_reveal: surfaces.min(available - files_controls).max(0.0),
        files_controls,
    }
}

/// Give a thread's closed conversation its tab back.
fn reopen_closed_thread_tab(settings: &mut UiSettings, key: &str, chat_id: &str) {
    if let Some(closed) = settings.closed_thread_conversations.get_mut(key) {
        closed.retain(|id| id != chat_id);
        if closed.is_empty() {
            settings.closed_thread_conversations.remove(key);
        }
    }
}

impl Shell {
    pub(super) fn overview_content_left(&self, cx: &App) -> f32 {
        (self.sidebar_now(cx) + Theme::SPACE_LG).max(
            self.title_bar_content_start()
                + TITLEBAR_ACTION_SLOT_WIDTH * self.titlebar_plus_alpha(cx),
        )
    }

    /// The same binding navigates the focused pane. Keep the persisted action
    /// IDs so existing user keymaps and the native browser bridge still work.
    pub(super) fn cycle_navigation(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.navigation_overlay_open(cx) {
            return;
        }
        if self.pull_request_pane_open() && self.navigation_focus.in_right(window, cx) {
            self.cycle_pull_request_tabs(forward, window, cx);
        } else if matches!(self.route, Route::Chat)
            && self.right_pane_open(cx)
            && self.navigation_focus.in_right(window, cx)
        {
            let rows = self.right_surface_rows(cx);
            if rows.len() <= 1 {
                return;
            }
            let active = self.resolved_right_active(cx);
            let at = rows.iter().position(|(surface, ..)| *surface == active);
            let next = match (at, forward) {
                (Some(at), true) => (at + 1) % rows.len(),
                (Some(at), false) => (at + rows.len() - 1) % rows.len(),
                (None, true) => 0,
                (None, false) => rows.len() - 1,
            };
            self.activate_right_surface(rows[next].0, window, cx);
        } else {
            self.cycle_session(forward, cx);
        }
    }

    pub(super) fn navigation_overlay_open(&self, cx: &App) -> bool {
        self.overlay_owns_keyboard(cx)
            || self.delete_confirm.is_some()
            || self.zapper_ui.dialog.is_some()
            || self.zapper_overlay_open()
            || self.delete_space_confirm.is_some()
            || self.chat_rename.is_some()
            || self.rename_space_dialog.is_some()
            || self.chat(cx).discard_working_tree.is_some()
            || self.chat_menu.get().is_some()
            || self.pull_request_pane.menu.get().is_some()
            || self.space_menu.get().is_some()
            || self.user_menu.get().is_some()
            || self.spaces_menu.get().is_some()
            || self.chat(cx).right_plus.get().is_some()
            || self.chat(cx).open_in.menu.get().is_some()
            || !self.chat(cx).pending_file_closes.is_empty()
            || self.pending_exit.is_some()
    }
}

impl ChatSurface {
    pub(super) fn activate_right_surface(
        &mut self,
        surface: RightSurface,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_right_was_focused(true, cx);
        self.conversation_composer(cx)
            .update(cx, |composer, _| composer.focus_pending = false);
        // Establish a stable target before detaching the old editor. Read-only
        // surfaces keep it; editable surfaces claim their own focus below/on mount.
        window.focus(&self.chrome.navigation_focus.right, cx);
        self.set_right_active(surface, cx);
        self.focus_right_file_editor(surface, window, cx);
    }

    pub(super) fn restore_right_focus_after_close(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.right_pane_open(cx) {
            self.activate_right_surface(self.resolved_right_active(cx), window, cx);
        } else {
            self.set_right_was_focused(false, cx);
            window.focus(&self.conversation_composer(cx).focus_handle(cx), cx);
        }
    }

    /// Navigation requests focus once the destination composer renders.
    pub(super) fn focus_composer(&mut self, cx: &mut Context<Self>) {
        self.conversation_composer(cx).update(cx, |composer, cx| {
            composer.focus_pending = true;
            cx.notify();
        });
    }
}

impl Shell {
    /// Ctrl+Tab / Ctrl+Shift+Tab: step through the sidebar's Sessions list in
    /// the order it is drawn. Selection is immediate (no MRU overlay held open
    /// on the modifier) — one press, one session.
    ///
    /// Works from Settings too, landing back in chat like a jump; the
    /// shortcut recorder intercepts these keys while it records. Quiet under
    /// a keyboard-owning overlay: gpui dispatches a matched binding before any
    /// `on_key_down`, so a cycle under the add-space palette would strand the
    /// overlay over a session the user never picked.
    pub(super) fn cycle_session(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.overlay_owns_keyboard(cx) {
            return;
        }
        if self.navigate_computer_chat(forward, None, cx) {
            return;
        }
        // The same list `render_active_rows` draws and the jump shortcuts
        // count — one model, so neither can drift from the screen.
        let order = self.sidebar_visible_order(&self.own_rows(), cx);
        let selected = self.current_sidebar_thread(cx).map(|id| RowId::parse(&id));
        if let Some(target) = cycle_target(&order, selected.as_ref(), forward) {
            self.open_sidebar_row(target, cx);
        }
    }
}

impl ChatSurface {
    /// Open a sidebar row: a local chat, a cloud chat, or a new cloud chat
    /// still being created.
    pub(super) fn open_sidebar_row(&mut self, row: RowId, cx: &mut Context<Self>) {
        match row {
            RowId::Chat(id) => self.open_chat(id, cx),
            RowId::Cloud(workspace) => self.open_cloud_workspace(&workspace, cx),
            RowId::Launch(key) => self.select_cloud_launch(&key, cx),
        }
    }

    /// Open a session from the sidebar: select it, the main area follows.
    pub(crate) fn open_chat(&mut self, chat_id: String, cx: &mut Context<Self>) {
        if !self.local_state.read(cx).zappers_enabled(cx)
            && self.source().read(cx).is_zapper_chat(&chat_id)
        {
            return;
        }
        // A cloud row's id opens its cloud chat.
        let row = RowId::parse(&chat_id);
        if row.is_cloud() {
            self.open_sidebar_row(row, cx);
            return;
        }
        // Leaving the new-chat canvas notes it as it is, for New thread.
        self.track_current_cloud_canvas(cx);
        let same_thread = {
            let state = self.source().read(cx);
            let target = state.chats.iter().find(|chat| chat.id == chat_id);
            let selected = state.selected_chat_row();
            target
                .zip(selected)
                .is_some_and(|(target, selected)| target.thread_id() == selected.thread_id())
        };
        if same_thread {
            self.activate_main_tab(None, cx);
        }
        self.keep_thread_tab_open(&chat_id, cx);
        self.close_command_palette(cx);
        // Opening any session steps the voice stage aside — including the one
        // already selected under it. The call keeps running in the background.
        self.set_voice_stage_open(false, cx);
        self.show_front(super::front_conversation::Front::Chat(chat_id), cx);
        self.set_route(Route::Chat, cx);
        self.focus_composer(cx);
        cx.notify();
    }

    /// `+` in the titlebar: open the new-session canvas. A set sidebar filter
    /// re-homes the canvas onto that project; under "All" the canvas reopens
    /// on the project/device it was left at (see `AppState::canvas_target`).
    /// It heads to the destination the user last picked (a computer, or
    /// Cloud on a repository); Cloud picks itself only before that first pick.
    ///
    /// A new chat always starts with the terminal hidden: when the drawer is
    /// open it just hides (detach, not close — the source chat's tabs and
    /// PTYs survive for the return trip).
    ///
    /// `project` (the per-project `+` on a sidebar group header) homes the
    /// canvas on that project and wins over the sidebar filter.
    pub(super) fn open_new_session(&mut self, project: Option<String>, cx: &mut Context<Self>) {
        if project.is_none() && self.chrome.filter_elsewhere {
            self.defer_root(cx, |shell, cx| {
                shell.route_filtered_new_session(cx);
            });
            return;
        }
        self.sync_cloud_tab_scope(cx);
        if !self.cloud_tab_navigation_ready(cx) {
            return;
        }
        // An unsent new chat comes back where it was headed, unless a
        // project (or the sidebar filter) asks for another.
        let unsent = self.take_unsent_canvas_destination(cx);
        if project.is_none() && self.chrome.settings.space_filter.is_none() {
            match unsent {
                Some(super::cloud_tabs::CanvasDestination::Cloud(row)) => {
                    let row = {
                        let state = self.source().read(cx);
                        (!state.cloud_access().withholds_cloud())
                            .then(|| {
                                state
                                    .cloud_sidebar_projects(cx)
                                    .into_iter()
                                    .find(|project| {
                                        project["canCreate"] != false
                                            && project["projectId"] == row["projectId"]
                                            && project["accountId"] == row["accountId"]
                                    })
                            })
                            .flatten()
                    };
                    if let Some(row) = row {
                        self.start_cloud_canvas(row, None, cx);
                        return;
                    }
                }
                Some(super::cloud_tabs::CanvasDestination::Local) => {
                    let pickers = self.chat.composer().read(cx).pickers().clone();
                    pickers.update(cx, |pickers, cx| pickers.leave_cloud_canvas(cx));
                    self.reset_new_session_canvas(None, cx);
                    return;
                }
                None => {}
            }
        }
        let remembered = self
            .chat
            .composer()
            .read(cx)
            .pickers()
            .read(cx)
            .remembered_destination()
            .cloned();
        if project.is_none() {
            let cloud_only = {
                let state = self.source().read(cx);
                // Only launch choices filter unavailable repositories. The
                // sidebar retains all projects and their existing history.
                let projects: Vec<_> = state
                    .cloud_sidebar_projects(cx)
                    .into_iter()
                    .filter(|project| project["canCreate"] != false)
                    .collect();
                let same = |left: &serde_json::Value, right: &serde_json::Value| {
                    left["projectId"] == right["projectId"]
                        && left["accountId"] == right["accountId"]
                };
                let current = state
                    .cloud_project
                    .as_ref()
                    .and_then(|selected| projects.iter().find(|row| same(row, selected)).cloned());
                // The repository the user last headed a new chat to on Cloud.
                let remembered_cloud = remembered
                    .as_ref()
                    .filter(|_| !state.cloud_access().withholds_cloud())
                    .and_then(|destination| {
                        projects
                            .iter()
                            .find(|row| destination.is_cloud_on(row))
                            .cloned()
                    });
                let filter = self
                    .chrome
                    .settings
                    .space_filter
                    .as_deref()
                    .and(self.chrome.project_filter.as_deref())
                    .and_then(|id| state.space_row(&id));
                let explicit_local =
                    filter
                        .or_else(|| state.selected_space_row())
                        .filter(|space| {
                            !zuse_protocol::projectless::is_projectless_cwd(Some(&space.path))
                        });
                let checkout_cloud = |space: &zuse_protocol::Space| {
                    space.remote_repository.as_deref().and_then(|remote| {
                        crate::cloud_destination::matching_project(remote, &projects)
                    })
                };
                match (remembered.as_ref(), remembered_cloud, explicit_local) {
                    // The user last chose a computer: Cloud never takes over.
                    (Some(NewChatDestination::Computer), _, _) => None,
                    // Cloud last time: back to its repository, keeping this
                    // checkout as Local when it is the same repository. A
                    // sidebar filter on a project picks that project instead.
                    (_, Some(project), local) if filter.is_none() => {
                        let local_space = local
                            .filter(|space| {
                                checkout_cloud(space).is_some_and(|row| same(row, &project))
                            })
                            .map(|space| space.id.clone());
                        Some((project, local_space))
                    }
                    (_, _, Some(space)) => {
                        // No pick yet (or its repository is gone): a project
                        // backed by a Cloud repository starts on Cloud for a
                        // subscriber, keeping the checkout as Local.
                        match crate::cloud_destination::new_chat(
                            checkout_cloud(space),
                            Some(&space.id),
                            state.cloud_access().subscribed(),
                            remembered.as_ref(),
                        ) {
                            crate::cloud_destination::NewChat::Cloud {
                                project,
                                local_space,
                            } => Some((project, local_space)),
                            crate::cloud_destination::NewChat::Local(_) => None,
                        }
                    }
                    (_, _, None) => current
                        .or_else(|| {
                            (!state.spaces.iter().any(|space| {
                                !zuse_protocol::projectless::is_projectless_cwd(Some(&space.path))
                            }))
                            .then(|| projects.into_iter().next())
                            .flatten()
                        })
                        .map(|project| (project, None)),
                }
            };
            if let Some((project, local_space)) = cloud_only {
                self.open_new_cloud_session_in(project, local_space, cx);
                return;
            }
        }
        // Headed for a computer: a Cloud destination left on the canvas
        // (another project's repository) must not carry over.
        let pickers = self.chat.composer().read(cx).pickers().clone();
        pickers.update(cx, |pickers, cx| pickers.leave_cloud_canvas(cx));
        self.reset_new_session_canvas(project, cx);
    }

    /// A sidebar project's plus: a new chat on that project, whatever the
    /// last one was on. A project backed by a Cloud repository starts on
    /// Cloud (the checkout stays the Local pick) unless the user last headed
    /// a new chat to a computer; the project is what the next one reopens on.
    pub(super) fn open_new_chat_in_project(
        &mut self,
        cloud_project: Option<serde_json::Value>,
        space: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let pickers = self.chat.composer().read(cx).pickers().clone();
        let subscribed = self.source().read(cx).cloud_access().subscribed();
        let choice = crate::cloud_destination::new_chat(
            cloud_project.as_ref(),
            space.as_deref(),
            subscribed,
            pickers.read(cx).remembered_destination(),
        );
        let cloud = match &choice {
            crate::cloud_destination::NewChat::Cloud { project, .. } => Some(project.clone()),
            crate::cloud_destination::NewChat::Local(_) => None,
        };
        pickers.update(cx, |pickers, _| {
            pickers.remember_new_chat_project(space, cloud.as_ref())
        });
        match choice {
            crate::cloud_destination::NewChat::Cloud {
                project,
                local_space,
            } => self.open_new_cloud_session_in(project, local_space, cx),
            crate::cloud_destination::NewChat::Local(space) => self.open_new_session(space, cx),
        }
    }

    /// Reuse the current native conversation surface; callers choose its destination.
    pub(super) fn reset_new_session_canvas(
        &mut self,
        project: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.reset_canvas(project, None, cx);
    }

    pub(super) fn reset_computer_canvas(
        &mut self,
        project: crate::pickers::ComputerProject,
        cx: &mut Context<Self>,
    ) {
        self.reset_canvas(None, Some(project), cx);
    }

    fn reset_canvas(
        &mut self,
        project: Option<String>,
        computer_project: Option<crate::pickers::ComputerProject>,
        cx: &mut Context<Self>,
    ) {
        if !self.cloud_tab_navigation_ready(cx) {
            return;
        }
        self.close_command_palette(cx);
        self.set_voice_stage_open(false, cx);
        self.set_route(Route::Chat, cx);
        // Pre-hide before the selection flips so the state change can't
        // auto-create a canvas tab (the panel's observer runs on the same
        // update). The source chat's flag stays set — returning restores it.
        let was_open = self.terminal_open(cx)
            || self
                .chat
                .terminal()
                .is_some_and(|panel| panel.read(cx).is_open());
        if was_open {
            self.chat.terminal_tween = None;
            if let Some(panel) = self.chat.terminal().cloned() {
                panel.update(cx, |panel, cx| panel.set_open(false, cx));
            }
        }
        // Leaving a chat first restores the canvas's own target.
        let restores = self.source().read(cx).canvas_target.is_some();
        self.show_front(super::front_conversation::Front::Canvas, cx);
        self.focus_composer(cx);
        let explicit_computer = computer_project.is_some();
        if let Some(project) = computer_project {
            let pickers = self.chat.composer().read(cx).pickers().clone();
            pickers.update(cx, |pickers, cx| {
                pickers.select_computer_canvas(project, cx)
            });
        } else {
            let target = {
                let state = self.source().read(cx);
                project
                    .or_else(|| self.chrome.project_filter.clone())
                    .filter(|id| state.space_row(id).is_some())
            };
            if target.is_some() {
                self.source().update(cx, |s, cx| s.select_space(target, cx));
            } else if !restores && self.chat.front.remote().is_none() {
                // A runtime swap can leave no set-aside canvas. Restore this
                // computer's saved opt-out in that case.
                let defaults = crate::settings::composer::ComposerDefaults::load(&self.data_dir);
                if defaults.no_project {
                    self.source().update(cx, |s, cx| {
                        s.select_space(None, cx);
                        if let Some(device) = defaults.device {
                            s.select_device(device, cx);
                        }
                    });
                }
            }
        }
        // The canvas never restores a drawer: a previously opened canvas
        // terminal must not pop open on a fresh new chat.
        let key = self.panel_key(cx);
        if self.chat.panels.get(&key).terminal_open {
            self.chat.panels.update(&key, |panels| {
                panels.terminal_open = false;
            });
        }
        self.chat.terminal_tween = None;
        if let Some(panel) = self.chat.terminal().cloned()
            && panel.read(cx).is_open()
        {
            panel.update(cx, |panel, cx| panel.set_open(false, cx));
        }
        cx.notify();
        if !explicit_computer {
            self.initialize_new_cloud_canvas(cx);
        }
    }
}

impl Shell {
    /// The trailing titlebar strip follows the columns beneath it.
    pub(super) fn titlebar_trailing_layout(&self, on_canvas: bool, cx: &App) -> TitlebarTrailing {
        let sidebar_now = self.sidebar_now(cx);
        let plus_inset = TITLEBAR_ACTION_SLOT_WIDTH * self.titlebar_plus_alpha(cx);

        // Keep the tabs one small space inside the card, and slide them toward
        // the control cluster as the sidebar collapses.
        let content_left = (sidebar_now + self.workspace_gutter() + Theme::SPACE_SM).max(
            self.title_bar_content_start()
                + TITLEBAR_ACTION_SLOT_WIDTH * self.titlebar_plus_alpha(cx),
        );

        // Trailing titlebar section. With the changes pane open this is the
        // PANE'S HEADER — a strip exactly as wide as the pane carrying its
        // controls (scope dropdown, ref selector, fold-all from the Changes
        // entity; expand + close shell-side). It lives up here because the
        // titlebar overlay owns this band's hit-testing: controls mounted in
        // the pane itself would sit under the drag region and never see a
        // click. Closed, it is just the stable open/close toggle. Hidden on
        // the new-session canvas (user request) — nothing to diff yet.
        let fit = self.horizontal_fit(cx);
        let right_pane_visible = !on_canvas
            && ((fit.right
                && (self.right_pane_open(cx) || self.tween_active(self.chat(cx).right_tween)))
                || self.chat_surface.read(cx).fit_exit_width(1).is_some());
        let takeover = right_pane_visible
            && (self.chat(cx).right_pane_expanded
                || self.tween_active(self.chat(cx).main_takeover_tween));
        // In takeover the title hides and the strip owns the whole band, so
        // the row's left inset pulls back to the sidebar seam — the title
        // inset would push the scope dropdown off the pane's own left gutter
        // (user report: misaligned dead space). With the sidebar COLLAPSED
        // the seam is the window edge, where the traffic lights + nav
        // cluster overlay lives — the strip must still clear it, but only
        // just: `title_bar_content_start` carries the identity-group margin the
        // strip doesn't want (it brings its own 8px pad), and doubling up
        // read as a hole after the `+` (user report).
        let row_left = if takeover {
            // The surface tabs must LEFT-ALIGN with the pane's own rows (the
            // diff options and stats strip carry an 8px box gutter off the
            // seam — user report: rows started at different insets). The
            // strip's width is capped to `avail`, which subtracts the row's
            // 8px child gap — pulling row_left 8 LEFT of the seam cancels
            // that, so the uncapped strip starts exactly at the seam and its
            // own 8px pad lands the first chip on the pane gutter. The
            // window-control cluster still wins while the sidebar is
            // collapsed (the chips clear it instead of underlapping).
            let cluster_end =
                self.title_bar_content_start() - TITLEBAR_IDENTITY_GAP + plus_inset - 14.0;
            (sidebar_now - 8.0).max(cluster_end)
        } else {
            content_left
        };
        let row_gap = 8.0;
        let files_width = self.files_visible_width(cx);
        let right_pad = self.titlebar_right_pad(TITLEBAR_ACTION_EDGE_INSET);
        // The title row's gaps are outside the fixed-width panel controls.
        let gap_budget = if takeover { row_gap } else { row_gap * 3.0 };
        // Match the surface's visible width, including its resize bounce,
        // so the header follows the pane seam as the sidebar moves.
        let right_visible = self.right_visible_width(cx);
        let widths = panel_titlebar_widths(
            right_visible,
            files_width,
            self.viewport_width - row_left - right_pad - gap_budget,
            right_pad,
        );
        // Match the pane's stable inner width during open/close. Reflowing
        // the scroller on every masked frame clamps its scroll offset and
        // makes the tabs jump when the close is reversed.
        let content_width = panel_titlebar_widths(
            self.right_content_width(self.right_target(cx), cx),
            files_width,
            self.viewport_width - row_left - right_pad - gap_budget,
            right_pad,
        )
        .surface_reveal
        .max(widths.surface_reveal);
        TitlebarTrailing {
            fit,
            right_pane_visible,
            takeover,
            row_left,
            row_gap,
            right_pad,
            widths,
            content_width,
        }
    }
}

impl ChatSurface {
    /// The strip's `+`: a new conversation in the selected thread, sharing
    /// its checkout, opened as the active tab. The thread's computer is
    /// named once, by the `ChatRef` of the tab it was added from: the
    /// conversation is created, reconciled and opened on that computer even
    /// if another computer's chat comes in front meanwhile.
    pub(super) fn add_thread_conversation(&mut self, cx: &mut Context<Self>) {
        if self.chat.thread_conversation_creating
            || self.source().read(cx).selected_chat_is_zapper_coordinator()
        {
            return;
        }
        let Some(origin) = self.front_chat_ref(cx) else {
            return;
        };
        let Some(source) = self.source_for(&origin.computer) else {
            return;
        };
        let state = source.read(cx);
        let Some(selected) = state
            .chats
            .iter()
            .find(|chat| chat.id == origin.chat)
            .filter(|chat| !chat.archived)
        else {
            return;
        };
        let Some(engine) = state.engine().cloned() else {
            return;
        };
        let root = selected.thread_id().to_owned();
        let device = selected.device_id.clone();
        let runtime_generation = state.runtime_generation;
        self.chat.thread_conversation_creating = true;
        cx.spawn(async move |this, cx| {
            let result = engine.client().call_as::<zuse_protocol::Chat>(methods::CREATE_THREAD_SESSION,
                serde_json::json!({"chatId": uuid::Uuid::new_v4().to_string(), "threadId": root, "targetDeviceId": device})).await;
            let created = result.as_ref().ok().map(|chat| (chat.id.clone(), chat.device_id.clone()));
            let _ = this.update(cx, |this, cx| {
                this.chat.thread_conversation_creating = false;
                let Some(source) = this.source_for(&origin.computer) else { return; };
                let state = source.read(cx);
                if state.workspace_content_revoked || !state.engine().is_some_and(|current| current.same_connection(&engine)) { return; }
                this.finish_thread_conversation(runtime_generation, &origin, result.map_err(|error| error.to_string()), cx);
                cx.notify();
            });
            if let Some((id, device)) = created {
                loop {
                    let pending = this.update(cx, |this, cx| {
                        this.source_for(&origin.computer).is_some_and(|source| {
                            let state = source.read(cx);
                            state.runtime_generation == runtime_generation
                                && state.created_chat(&id).is_some()
                        })
                    }).unwrap_or(false);
                    if !pending { break; }
                    let result = engine.client().call_as::<serde_json::Value>(
                        methods::GET_THREAD_CONVERSATION,
                        serde_json::json!({"chatId": id, "targetDeviceId": device}),
                    ).await;
                    if let Ok(value) = result
                        && let Some(chat) = value.get("chat")
                        && let Ok(chat) = serde_json::from_value::<Option<zuse_protocol::Chat>>(chat.clone()) {
                        let _ = this.update(cx, |this, cx| {
                            let Some(source) = this.source_for(&origin.computer) else { return; };
                            source.update(cx, |state, cx| {
                                if state.runtime_generation != runtime_generation { return; }
                                if state.reconcile_pending_thread_conversation(&id, chat) {
                                    cx.notify();
                                }
                            });
                        });
                    }
                    cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
                }
            }
        }).detach();
        cx.notify();
    }

    /// A conversation added to `origin`'s thread was created (or failed):
    /// it joins `origin`'s computer's chats, and opens if `origin` is still
    /// the chat in front.
    pub(super) fn finish_thread_conversation(
        &mut self,
        runtime_generation: u64,
        origin: &crate::computers::ChatRef,
        result: Result<zuse_protocol::Chat, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(source) = self.source_for(&origin.computer) else {
            return;
        };
        if source.read(cx).runtime_generation != runtime_generation {
            return;
        }
        let still_selected = matches!(self.chrome.route, Route::Chat)
            && self.front_chat_ref(cx).as_ref() == Some(origin);
        match result {
            Ok(chat) => {
                let id = chat.id.clone();
                source.update(cx, |state, cx| {
                    if !state.chats.iter().any(|row| row.id == id) {
                        state.note_created_chat(chat);
                        cx.notify();
                    }
                });
                if still_selected {
                    self.open_chat(id, cx);
                }
            }
            Err(error) if still_selected => self
                .chat
                .composer()
                .update(cx, |composer, cx| composer.show_error(error, cx)),
            Err(error) => crate::toast::error(cx, error),
        }
    }

    /// The local thread adapter: the selected thread's top-level
    /// conversations from the chat registry (its first conversation, then
    /// by creation), with the tabs the user closed kept in settings.
    pub(super) fn thread_strip(&self, cx: &App) -> Option<super::conversation_strip::FrontStrip> {
        use super::conversation_strip::{FrontStrip, Owner, Strip};
        let state = self.source().read(cx);
        let selected = state.selected_chat_row()?;
        let root = selected.thread_id().to_owned();
        let mut rows: Vec<_> = state
            .chats
            .iter()
            .filter(|chat| {
                chat.thread_id() == root && chat.parent_chat_id.is_none() && !chat.archived
            })
            .cloned()
            .collect();
        rows.sort_by(|a, b| (a.id != root, a.created_at).cmp(&(b.id != root, b.created_at)));
        let closed = self
            .chrome
            .settings
            .closed_thread_conversations
            .get(&self.thread_tabs_key(&root))
            .map(Vec::as_slice)
            .unwrap_or_default();
        let order = rows.iter().map(|chat| chat.id.clone()).collect();
        let owner = Owner::Thread(root.clone());
        let strip = Strip::new(
            order,
            |id| !closed.iter().any(|closed| closed == id),
            &selected.id,
            owner.policy(),
        );
        Some(FrontStrip { owner, strip })
    }

    /// Where a thread's closed tabs are saved: its root chat on this shell's
    /// computer. Keys saved without a computer are this computer's.
    pub(super) fn thread_tabs_key(&self, root: &str) -> String {
        crate::computers::ChatRef::new(self.computer_key(), root).storage_key()
    }

    /// The tab leaves the thread's strip; the conversation stays in the
    /// thread.
    pub(super) fn close_thread_tab(&mut self, root: &str, chat_id: &str, cx: &mut Context<Self>) {
        let key = self.thread_tabs_key(root);
        let chat_id = chat_id.to_owned();
        self.update_settings(cx, move |settings| {
            let closed = settings
                .closed_thread_conversations
                .entry(key.clone())
                .or_default();
            if !closed.iter().any(|id| *id == chat_id) {
                closed.push(chat_id.clone());
            }
        });
    }

    /// A conversation opened in front has a tab again, so it keeps it when
    /// another tab comes forward. Without this a conversation closed earlier
    /// and opened from the sidebar would vanish the moment `+` added a tab.
    fn keep_thread_tab_open(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        let Some(root) = self
            .source()
            .read(cx)
            .chats
            .iter()
            .find(|chat| chat.id == chat_id)
            .map(|chat| chat.thread_id().to_owned())
        else {
            return;
        };
        let key = self.thread_tabs_key(&root);
        let Some(closed) = self.chrome.settings.closed_thread_conversations.get(&key) else {
            return;
        };
        if !closed.iter().any(|id| id == chat_id) {
            return;
        }
        let chat_id = chat_id.to_owned();
        self.update_settings(cx, move |settings| {
            reopen_closed_thread_tab(settings, &key, &chat_id);
        });
    }

    /// The open chat's file and commit-diff tabs as titlebar chips. Local and
    /// cloud conversation strips both end with them, so a file opened from
    /// the Files panel always gets a tab beside the chat it belongs to.
    pub(super) fn render_main_tab_chips(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = Theme::of(cx).clone();
        let main_tab = self.active_main_tab(cx);
        let tab_chip = |id: SharedString, title: SharedString, active: bool| {
            conversation_tab_chip(id, title, active, &theme)
        };
        let close_button =
            |id: SharedString, label: &'static str, active: bool, group: SharedString| {
                tab_close_button(id, label, active, group, &theme)
            };
        self.main_tab_rows(cx)
            .into_iter()
            .map(|row| {
                let main_tabs::MainTabRow {
                    tab,
                    title,
                    dirty,
                    path,
                } = row;
                let active = main_tab == Some(tab);
                // A file tab drags into a composer as a file mention.
                let drag = match tab {
                    main_tabs::MainTab::File(id) => {
                        self.workspace_path_for_surface(RightSurface::File(id), cx)
                    }
                    main_tabs::MainTab::Diff(_) => None,
                };
                let key = match tab {
                    main_tabs::MainTab::Diff(id) => format!("diff-{id}"),
                    main_tabs::MainTab::File(id) => format!("file-{id}"),
                };
                let group = SharedString::from(format!("main-tab-{key}"));
                let selector = group.to_string();
                let leading = match &path {
                    Some(path) => crate::file_icons::icon(
                        crate::file_icons::FileIconIdentity::file(path.as_ref()),
                        theme.appearance,
                    )
                    .size(px(14.))
                    .flex_none()
                    .into_any_element(),
                    None => icon(icons::GIT_BRANCH)
                        .size(px(13.))
                        .flex_none()
                        .text_color(theme.text_muted)
                        .into_any_element(),
                };
                let close_label = match tab {
                    main_tabs::MainTab::File(_) => "Close file",
                    main_tabs::MainTab::Diff(_) => "Close diff",
                };
                // An unsaved file keeps a dot in the close slot until hovered.
                let close = close_button(
                    SharedString::from(format!("main-tab-close-{key}")),
                    close_label,
                    dirty,
                    group.clone(),
                )
                .relative()
                .when(dirty, |slot| {
                    slot.child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(if active {
                                theme.accent_fill()
                            } else {
                                theme.surface
                            })
                            .rounded(px(4.))
                            .group_hover(group.clone(), |d| d.opacity(0.))
                            .child(div().size(px(6.)).rounded_full().bg(theme.text_muted)),
                    )
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.close_main_tab(tab, cx);
                }));
                tab_chip(group.clone(), title.clone(), active)
                    .group(group.clone())
                    .pr(px(4.))
                    .debug_selector(move || selector.clone())
                    .when_some(path, |chip, path| {
                        chip.tip(path)
                            .tooltip_show_delay(std::time::Duration::from_millis(350))
                    })
                    .when_some(drag, |chip, drag| {
                        chip.on_drag(drag, |payload, _, _, cx| {
                            cx.stop_propagation();
                            crate::files::workspace_path_drag_ghost(payload, cx)
                        })
                    })
                    .child(leading)
                    .child(fitted_tab_title(format!("main-tab-title-{key}"), title))
                    .child(close)
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.close_main_tab(tab, cx);
                        }),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.focus_main_tab(Some(tab), window, cx)
                    }))
                    .into_any_element()
            })
            .collect::<Vec<_>>()
    }

    /// How the thread's open tabs draw. Tabs whose agent is mid-turn trade
    /// their agent icon for the activity glyph, so work in a background tab
    /// stays visible.
    pub(super) fn thread_strip_tabs(
        &self,
        open: &[String],
        cx: &App,
    ) -> Vec<super::conversation_strip::StripTab> {
        let state = self.source().read(cx);
        let now = Utc::now();
        open.iter()
            .filter_map(|id| state.chats.iter().find(|chat| chat.id == *id))
            .map(|chat| {
                let (working, background) = thread_tab_activity(state, chat, now);
                super::conversation_strip::StripTab {
                    id: chat.id.clone(),
                    title: conversation_tab_title(chat.title.as_deref())
                        .to_owned()
                        .into(),
                    brand: chat.config.as_ref().map(crate::pickers::chat_provider),
                    model: chat.config.as_ref().and_then(|c| c.model.clone()),
                    working,
                    background,
                }
            })
            .collect()
    }

    /// A brand-new thread has only its empty initial conversation: its strip
    /// waits for the first prompt, unless something else needs it.
    pub(super) fn thread_strip_waits(
        &self,
        strip: &super::conversation_strip::Strip,
        tabs: &[super::conversation_strip::StripTab],
        cx: &App,
    ) -> bool {
        let state = self.source().read(cx);
        let empty_initial_conversation = state
            .selected_chat_row()
            .is_some_and(|selected| selected.last_message_at.is_none())
            && state.transcript.is_empty()
            && state.pending_echoes().is_empty()
            && state.queue.is_empty();
        strip.open.len() == 1
            && empty_initial_conversation
            && tabs.iter().all(|tab| !tab.working)
            && self.review_surface(cx).is_none()
    }
}

impl Shell {
    /// Side chats of the open conversation list after its siblings; they
    /// open in the right pane, beside the conversation they branch from.
    pub(super) fn render_side_chat_chips(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let state = self.state.read(cx);
        let Some(selected) = state.selected_chat_row() else {
            return Vec::new();
        };
        let mut side_chats: Vec<_> = state
            .chats
            .iter()
            .filter(|chat| {
                chat.parent_chat_id.as_deref() == Some(selected.id.as_str()) && !chat.archived
            })
            .cloned()
            .collect();
        side_chats.sort_by_key(|chat| chat.created_at);
        let now = Utc::now();
        let activity: Vec<_> = side_chats
            .iter()
            .map(|chat| thread_tab_activity(state, chat, now))
            .collect();
        side_chats
            .into_iter()
            .zip(activity)
            .map(|(chat, (working, background))| {
                let title: SharedString = chat
                    .title
                    .clone()
                    .or_else(|| chat.last_message_preview.clone())
                    .unwrap_or_else(|| "Side chat".into())
                    .into();
                let brand = chat.config.as_ref().map(|c| {
                    crate::pickers::agent_brand_icon(
                        crate::pickers::chat_provider(c),
                        c.model.as_deref(),
                    )
                });
                let id = chat.id;
                let rename = self.rename_input_for(&id, ChatRenameSurface::Tab);
                let (open_id, menu_id, rename_id) = (id.clone(), id.clone(), id.clone());
                conversation_tab_chip(
                    SharedString::from(format!("side-chat-tab-{id}")),
                    title.clone(),
                    false,
                    theme,
                )
                .child(if working {
                    div()
                        .size(px(14.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(crate::loaders::mini_glyph_spinner(
                            format!("side-chat-working-{id}"),
                            2.0,
                            theme.loader_glyph(),
                            cx.entity_id(),
                            cx,
                        ))
                        .into_any_element()
                } else if background > 0 {
                    crate::background_work::mark(
                        format!("side-chat-background-{id}"),
                        14.,
                        crate::background_work::TAB_LOADER,
                        background,
                        theme,
                        cx,
                    )
                } else {
                    icons::brand_icon(
                        brand.map_or(icons::CHAT_ROUND_LINE, |(path, _)| path),
                        14.,
                        brand.and_then(|(_, tint)| tint).unwrap_or(theme.text_muted),
                    )
                })
                .child(match rename {
                    Some(input) => div().w(px(120.)).child(input).into_any_element(),
                    None => fitted_tab_title(format!("side-chat-tab-title-{id}"), title)
                        .into_any_element(),
                })
                .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                    if event.click_count() >= 2 {
                        this.open_rename_chat(&this.own_rows(), rename_id.clone(), cx);
                    } else {
                        this.open_child_chat_tab(&open_id, cx);
                    }
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.chat_menu.open(ChatMenuState {
                            computer: this.front_key(cx),
                            chat_id: menu_id.clone(),
                            tab: None,
                            position: event.position,
                            page: ChatMenuPage::Root,
                            sidebar_actions: false,
                        });
                        cx.notify();
                    }),
                )
                .into_any_element()
            })
            .collect()
    }
}

impl Shell {
    pub(super) fn render_session_title_bar(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::of(cx).clone();
        // The canvas titles as NOTHING (user request — a "New session"
        // header over the empty canvas was noise); the bar keeps its height,
        // drag region, and buttons. Where a session runs, and its side-chat
        // and project actions, live in the session card.
        let on_canvas = !self.has_conversation(cx);

        // The new-session `+` renders in the WINDOW-CONTROL CLUSTER whenever a
        // session is selected (`render_titlebar_cluster`) — this row budgets
        // one button slot so the title never sits under it.
        let TitlebarTrailing {
            fit,
            right_pane_visible,
            takeover,
            row_left,
            row_gap,
            right_pad,
            widths,
            content_width,
        } = self.titlebar_trailing_layout(on_canvas, cx);

        let details_toggle = self.zapper_panel_on_right(cx);
        let details_open = details_toggle && self.zapper_ui.panel_chat.is_some();
        let trailing: Option<gpui::AnyElement> = if on_canvas {
            None
        } else {
            let mut controls = div()
                .id("right-titlebar-controls")
                .debug_selector(|| "right-titlebar-controls".into())
                .flex_none()
                .h_full()
                .flex()
                .flex_row()
                .items_center()
                // The transcript extends under this band (it fades beneath
                // the tab strip); a wheel over the tabs must scroll the
                // strip, never the surface behind it.
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation());
            // The open conversation stays open when snoozed or settled; a
            // quiet label says why it left the sidebar, with Reopen.
            controls = controls.children(self.render_attention_pill(&self.own_rows(), &theme, cx));
            if right_pane_visible {
                // The right pane's SURFACE TABS — the diff
                // options that used to live here moved into the pane's own
                // second row; expand stays in this band (user request).
                let show_pane_controls =
                    widths.surface_reveal >= RIGHT_PANE_HEADER_CONTROLS_MIN_WIDTH;
                // The toggle is the fixed right-edge anchor, like the left
                // sidebar control. Only the tabs + expand section reveals to
                // its left; including the toggle in this animated width
                // compressed both icons into the same clipped box at open.
                controls = controls.child(
                    div()
                        .w(px(widths.surface_reveal))
                        .h_full()
                        .flex_none()
                        .relative()
                        .overflow_hidden()
                        .child(
                            div()
                                .debug_selector(|| "right-titlebar-content".into())
                                .absolute()
                                .right_0()
                                .top_0()
                                .w(px(content_width))
                                .h_full()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .overflow_hidden()
                                // 8 + the trigger's own 8px pad = the pane's 16px
                                // text gutter. The 4px right padding is the stable
                                // gap before the fixed toggle.
                                .when(show_pane_controls, |el| {
                                    el.pl(px(8.0))
                                        .pr(px(4.0))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .h_full()
                                                .overflow_hidden()
                                                .child(self.render_right_tab_strip(window, cx)),
                                        )
                                        .child(header_icon_button(
                                            "expand-changes",
                                            right_pane_expand_icon(
                                                self.chat(cx).right_pane_expanded,
                                            ),
                                            if self.chat(cx).right_pane_expanded {
                                                "Collapse panel"
                                            } else {
                                                "Expand panel"
                                            },
                                            &theme,
                                            cx.listener(|this, _, _, cx| {
                                                this.toggle_right_pane_expand(cx)
                                            }),
                                        ))
                                }),
                        ),
                );
            }
            // The explorer slot sits over the explorer column and carries the
            // fixed right-edge anchor — the pane toggle — which stays mounted
            // at one position while the surface tabs reveal to its left. The
            // explorer's own search and visibility controls live in its
            // secondary header.
            Some(
                controls
                    .when(!details_toggle, |controls| {
                        controls.child(
                            div()
                                .w(px(widths.files_controls))
                                .h_full()
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(header_icon_button_with(
                                    "toggle-changes",
                                    icons::sidebar_glyph(
                                        motion::state_t(
                                            "toggle-changes",
                                            self.right_pane_open(cx) && fit.right,
                                            motion::GLYPH_STATE,
                                            self.reduced_motion,
                                        ),
                                        true,
                                        16.,
                                        theme.text_muted,
                                    ),
                                    ShortcutId::ToggleChanges.label(),
                                    cx.listener(|this, _, _, cx| this.toggle_right_pane(cx)),
                                )),
                        )
                    })
                    .into_any_element(),
            )
        };

        // The session card's toggle belongs to the transcript: it ends the
        // transcript's stretch of the titlebar, left of the side pane's tabs
        // when one is open, else just left of the explorer toggle.
        // The conversation's own top-bar actions, in the reference order:
        // Open in, the environment summary, then the bottom terminal; the
        // right pane's toggle anchors the far edge.
        // A Zapper's coordinator has no repository, branch or environment to show.
        let source = self.front_source(cx).read(cx);
        let zapper_coordinator = source.selected_chat_is_zapper_coordinator();
        let sidebar = self.sidebar_now(cx);
        let right = self
            .chat_frame
            .right_override
            .unwrap_or_else(|| self.right_visible_width(cx));
        let chat_width = self.chat_surface.read(cx).main_target_width(right, cx);
        let zapper_identity = (!takeover && !on_canvas)
            .then(|| {
                if !self.state.read(cx).zappers_enabled(cx) {
                    return None;
                }
                let id = source.selected_chat.as_deref()?;
                let owner = source.coordinator_for_chat(id).or_else(|| {
                    source
                        .zappers
                        .iter()
                        .find(|z| z.workers.iter().any(|worker| worker.chat_id == id))
                })?;
                let target = owner.coordinator_chat_id.clone();
                let available =
                    self.viewport_width - row_left - self.right_visible_width(cx) - right_pad;
                let role = "Thread";
                if zapper_coordinator {
                    // Center over the actual chat column, independently of the
                    // titlebar controls, which extend across the inspector.
                    let hover = motion::state_t(
                        &format!("zapper-identity-{id}"),
                        self.zapper_ui.identity_hovered,
                        motion::HOVER_FADE,
                        self.reduced_motion,
                    );
                    let width = (chat_width - (340. - right * 2.).max(36.))
                        .clamp(64., 280.)
                        .min(chat_width);
                    return Some(
                        div()
                            .absolute()
                            .left(px(sidebar
                                + self.workspace_gutter()
                                + (chat_width - width) / 2.))
                            .w(px(width))
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .id("zapper-identity")
                                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                        this.zapper_ui.identity_hovered = *hovered;
                                        cx.notify();
                                    }))
                                    .role(gpui::Role::Button)
                                    .aria_label(format!("{} details", owner.config.name))
                                    .aria_expanded(details_open)
                                    .tab_index(0)
                                    .h(px(32.))
                                    .pl(px(6.))
                                    .pr(px(9.))
                                    .rounded_full()
                                    .bg(motion::mix(
                                        if details_open {
                                            theme.muted_fill()
                                        } else {
                                            theme.surface_raised
                                        },
                                        theme.element_hover,
                                        hover,
                                    ))
                                    .cursor_pointer()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.zapper_ui.identity_hovered = false;
                                        this.toggle_right_pane(cx)
                                    }))
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .text_size(px(14.))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(theme.text)
                                    .child(
                                        zapper_avatar::zapper_mascot(
                                            &zapper_avatar::zapper_face_in(source, owner),
                                            22.,
                                        )
                                        .flex_none(),
                                    )
                                    .child(
                                        div()
                                            .ml(px(7.))
                                            .min_w_0()
                                            .truncate()
                                            .child(owner.config.name.clone()),
                                    )
                                    .when(hover > 0., |pill| {
                                        pill.child(
                                            div()
                                                .flex_none()
                                                .flex()
                                                .items_center()
                                                .justify_end()
                                                .w(px(19. * hover))
                                                .overflow_hidden()
                                                .opacity(hover)
                                                .child(
                                                    icons::icon(if details_open {
                                                        icons::ALT_ARROW_DOWN
                                                    } else {
                                                        icons::ALT_ARROW_RIGHT
                                                    })
                                                    .size(px(12.))
                                                    .flex_none()
                                                    .text_color(theme.text_muted),
                                                ),
                                        )
                                    }),
                            )
                            .into_any_element(),
                    );
                }
                Some(
                    div()
                        .id("zapper-identity")
                        .role(gpui::Role::Button)
                        .aria_label(format!("{} · {role}", owner.config.name))
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .min_w_0()
                        .max_w(px((available - 176.).clamp(80., 320.)))
                        .h(px(34.))
                        .pl(px(9.))
                        .pr(px(14.))
                        .rounded_full()
                        .border_1()
                        .border_color(theme.hairline(0.1))
                        .bg(theme.surface_raised)
                        .cursor_pointer()
                        .hover(|d| d.border_color(theme.hairline(0.22)))
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.open_chat(target.clone(), cx)),
                        )
                        .child(
                            zapper_avatar::zapper_mascot(
                                &zapper_avatar::zapper_face_in(source, owner),
                                24.,
                            )
                            .flex_none(),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(theme.text)
                                .text_size(px(14.))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .child(owner.config.name.clone()),
                        )
                        .when(available >= 390., |d| {
                            d.child(
                                div()
                                    .flex_none()
                                    .text_color(theme.text_muted)
                                    .text_size(px(13.))
                                    .child(format!("· {role}")),
                            )
                        })
                        .into_any_element(),
                )
            })
            .flatten();
        let has_zapper = zapper_identity.is_some();
        // Neither does a Zapper thread that hasn't created its worktree yet.
        let no_checkout =
            zapper_coordinator || self.state.read(cx).selected_chat_awaits_zapper_worktree();
        let session_info_toggle = (!takeover && !on_canvas && !no_checkout).then(|| {
            let open = self.session_info_visible(cx);
            header_icon_button(
                "toggle-session-info",
                icons::LIST,
                "Toggle environment summary",
                &theme,
                cx.listener(|this, _, _, cx| this.toggle_session_info(cx)),
            )
            .role(gpui::Role::Button)
            .aria_label(tr(cx, msg::chat::top_bar_toggle_environment_summary))
            .aria_selected(open)
            .flex_none()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.note_session_info_press(cx)),
            )
            .when(open, |button| button.bg(theme.text.opacity(0.10)))
        });
        let open_in = if !takeover && !on_canvas && !no_checkout {
            self.render_open_in(&theme, cx)
        } else {
            None
        };
        let terminal_toggle =
            (!takeover && !on_canvas && !no_checkout && self.chat(cx).front.cloud().is_none())
                .then(|| {
                    let open = self.terminal_open(cx);
                    header_icon_button(
                        "toggle-bottom-terminal",
                        icons::PANEL_BOTTOM,
                        "Toggle bottom terminal",
                        &theme,
                        cx.listener(|this, _, window, cx| this.toggle_terminal(window, cx)),
                    )
                    .role(gpui::Role::Button)
                    .aria_label(tr(cx, msg::common::toggle_bottom_terminal))
                    .aria_selected(open)
                    .flex_none()
                    .when(open, |button| button.bg(theme.text.opacity(0.10)))
                });
        let identity = (!takeover && !zapper_coordinator).then(|| {
            div()
                .debug_selector(|| "titlebar-conversation-tabs".into())
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.0))
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                // Scrolls like the conversation strip, so chips past the
                // title bar's width stay reachable.
                .when(on_canvas, |row| {
                    row.child(
                        div()
                            .id("canvas-thread-tabs")
                            .flex()
                            .items_center()
                            .min_w_0()
                            .overflow_x_scroll()
                            .gap(px(8.0))
                            .children(self.sidebar_thread_tab_chips(&theme, cx)),
                    )
                })
                // A cloud chat's header carries only its tabs: no branch
                // picker and no startup text. The branch and progress live
                // in the environment summary.
                .when(!on_canvas, |row| {
                    row.children(self.render_conversation_strip(cx))
                })
                .into_any_element()
        });
        let cloud_info = if !takeover && !on_canvas {
            self.render_cloud_info(&theme, cx)
        } else {
            None
        };
        let agent_usage = if !takeover && !on_canvas {
            self.render_agent_usage(&theme, cx)
        } else {
            Vec::new()
        };
        let inner = div()
            .size_full()
            .relative()
            .flex()
            .items_center()
            .pt(px(Theme::SESSION_TITLEBAR_TOP_PAD))
            .gap(px(row_gap))
            .pl(px(row_left))
            .pr(px(right_pad))
            // In panel takeover the header strip spans the whole band — the
            // identity would sit UNDER it (both flex_none, the row overflows
            // and paint order stacks them), so it hides for the duration.
            // Expanded pane takeover keeps conversation tabs on a separate row.
            .when(!takeover, |el| {
                el.child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .overflow_hidden()
                        .flex()
                        .flex_row()
                        .items_center()
                        .children(identity),
                )
            })
            .when(takeover, |d| d.child(div().flex_1()))
            .children(zapper_identity)
            .child(
                div()
                    .flex_none()
                    .when(has_zapper, |d| d.flex_1().min_w_0().justify_end())
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .when(!takeover && !on_canvas, |row| {
                        row.children(self.chat_sharing.clone())
                    })
                    .children(cloud_info)
                    .children(agent_usage)
                    .children(open_in)
                    .children(session_info_toggle)
                    .children(terminal_toggle),
            )
            .children(trailing);

        // The unified window titlebar: full-width on the glass shell, ABOVE
        // the inset card. No bottom border — the card's own hairline is the
        // separation; the glass gutter shows between.
        let bar = div()
            .h(px(Theme::SESSION_TITLEBAR_HEIGHT))
            .flex_none()
            .child(inner);
        self.titlebar_drag_region("chat-titlebar", bar, cx)
            .into_any_element()
    }
}

/// `(working, background work)` for a local conversation's tab: the
/// background mark shows once its turn has ended.
fn thread_tab_activity(
    state: &AppState,
    chat: &zuse_protocol::Chat,
    now: DateTime<Utc>,
) -> (bool, u32) {
    match state.display_status_for(chat, now) {
        zuse_protocol::ChatIndicator::Working => (true, 0),
        zuse_protocol::ChatIndicator::Idle | zuse_protocol::ChatIndicator::Completed => {
            (false, state.background_work_for(&chat.id, now))
        }
        _ => (false, 0),
    }
}

/// A quiet 24px strip button: the `+` after the last tab and the history
/// clock at the strip's right end.
pub(super) fn strip_button(
    theme: &Theme,
    id: &'static str,
    glyph: &'static str,
    label: &'static str,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(label)
        .size(px(24.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(7.))
        .cursor_pointer()
        .hover(|d| d.bg(theme.muted_fill().opacity(0.6)))
        .tip(label)
        .child(icon(glyph).size(px(14.)).text_color(theme.text_muted))
}

#[cfg(feature = "browser-fixture")]
impl ChatSurface {
    /// Three conversations in the selected thread. `hover` moves the pointer
    /// over the second tab so captures show its ×.
    pub(super) fn fixture_seed_thread_conversations(
        &mut self,
        hover: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.source().read(cx).selected_chat.clone() else {
            return;
        };
        self.source().update(cx, |state, cx| {
            let Some(base) = state.chats.iter().find(|chat| chat.id == root).cloned() else {
                return;
            };
            for (id, title, harness, hours) in [
                (
                    "thread-review",
                    "Review the sync protocol",
                    zuse_protocol::HarnessId::Codex,
                    30,
                ),
                (
                    "thread-copy",
                    "Tidy onboarding copy",
                    zuse_protocol::HarnessId::ClaudeCode,
                    2,
                ),
                (
                    "thread-tests",
                    "Add snapshot tests",
                    zuse_protocol::HarnessId::Codex,
                    1,
                ),
            ] {
                let mut chat = base.clone();
                chat.id = id.into();
                chat.title = Some(title.into());
                chat.thread_id = Some(root.clone());
                chat.created_at = Utc::now() - chrono::Duration::hours(hours);
                chat.last_message_at = Some(chat.created_at);
                if let Some(config) = chat.config.as_mut() {
                    config.harness = harness;
                }
                state.chats.retain(|row| row.id != id);
                state.chats.push(chat);
            }
            cx.notify();
        });
        self.update_settings(cx, move |settings| {
            settings
                .closed_thread_conversations
                .insert(root.clone(), vec!["thread-review".into()]);
        });
        if hover {
            // The real pointer, so the strip's own hover styling shows.
            cx.spawn(async move |_, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(300))
                    .await;
                let pid = std::process::id().to_string();
                if let Ok(out) = std::process::Command::new("xdotool")
                    .args(["search", "--onlyvisible", "--pid", &pid])
                    .output()
                    && let Some(window) = String::from_utf8_lossy(&out.stdout).lines().next()
                {
                    let (x, y) = std::env::var("ZUSE_FIXTURE_HOVER")
                        .ok()
                        .and_then(|at| {
                            let (x, y) = at.split_once(',')?;
                            Some((x.to_owned(), y.to_owned()))
                        })
                        .unwrap_or_else(|| ("520".into(), "24".into()));
                    let _ = std::process::Command::new("xdotool")
                        .args(["mousemove", "--window", window, &x, &y])
                        .status();
                }
            })
            .detach();
        }
        cx.notify();
    }
}

/// The window's calls into its chat area (see `Shell::with_chat`).
impl Shell {
    pub(super) fn activate_right_surface(
        &mut self,
        surface: RightSurface,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.with_chat(cx, |chat, cx| {
            chat.activate_right_surface(surface, window, cx)
        })
    }

    #[cfg(feature = "browser-fixture")]
    #[cfg(feature = "browser-fixture")]
    pub(super) fn fixture_seed_thread_conversations(
        &mut self,
        hover: bool,
        cx: &mut Context<Self>,
    ) {
        self.with_chat(cx, |chat, cx| {
            chat.fixture_seed_thread_conversations(hover, cx)
        })
    }

    pub(super) fn focus_composer(&mut self, cx: &mut Context<Self>) {
        self.with_chat(cx, |chat, cx| chat.focus_composer(cx))
    }

    pub(crate) fn open_chat(&mut self, chat_id: String, cx: &mut Context<Self>) {
        if self.open_cloud_zapper_chat(&chat_id, cx) {
            return;
        }
        self.with_chat(cx, |chat, cx| chat.open_chat(chat_id, cx))
    }

    pub(super) fn open_new_chat_in_project(
        &mut self,
        cloud_project: Option<serde_json::Value>,
        space: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.with_chat(cx, |chat, cx| {
            chat.open_new_chat_in_project(cloud_project, space, cx)
        })
    }

    /// A new chat (New thread, ⌘N, `+`): it starts on this computer. Only
    /// the composer's Run on picker, or a project only another computer
    /// holds, starts one elsewhere (`open_new_session_on_front`).
    pub(super) fn open_new_session(&mut self, project: Option<String>, cx: &mut Context<Self>) {
        self.with_chat(cx, |chat, cx| {
            chat.show_local(cx);
            chat.open_new_session(project, cx)
        })
    }

    /// A new chat on the computer in front, once `front_computer` chose it.
    pub(super) fn open_new_session_on_front(
        &mut self,
        project: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.with_chat(cx, |chat, cx| chat.open_new_session(project, cx))
    }

    pub(super) fn open_sidebar_row(&mut self, row: RowId, cx: &mut Context<Self>) {
        self.with_chat(cx, |chat, cx| chat.open_sidebar_row(row, cx))
    }

    pub(super) fn render_main_tab_chips(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.with_chat(cx, |chat, cx| chat.render_main_tab_chips(cx))
    }

    pub(super) fn reset_new_session_canvas(
        &mut self,
        project: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.with_chat(cx, |chat, cx| chat.reset_new_session_canvas(project, cx))
    }

    pub(super) fn thread_strip_tabs(
        &self,
        open: &[String],
        cx: &App,
    ) -> Vec<super::conversation_strip::StripTab> {
        self.chat_surface.read(cx).thread_strip_tabs(open, cx)
    }

    pub(super) fn thread_strip_waits(
        &self,
        strip: &super::conversation_strip::Strip,
        tabs: &[super::conversation_strip::StripTab],
        cx: &App,
    ) -> bool {
        self.chat_surface
            .read(cx)
            .thread_strip_waits(strip, tabs, cx)
    }
}
