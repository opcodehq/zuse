//! The session-owned file tree, shown as the right pane's Files tab. Files
//! it opens become main-area tabs (see `main_tabs`).
//!
//! The width plumbing below predates the tab: the tree used to dock as its
//! own column. That column no longer opens (`ChatPanels::files_open` stays
//! false), so every width here resolves to zero.

use super::*;

/// Files kept per chat for the command palette's Recent Files.
const RECENT_FILES_PER_CHAT: usize = 20;

impl ChatSurface {
    /// Record `path` as the chat's most recently opened file.
    pub(super) fn note_recent_file(&mut self, chat_id: &str, path: &str, cx: &App) {
        if chat_id.is_empty() {
            return;
        }
        let key = self.panel_cache_key(chat_id, cx);
        let recent = self.chat.recent_files.entry(key).or_default();
        recent.retain(|candidate| candidate != path);
        recent.push_front(path.to_owned());
        recent.truncate(RECENT_FILES_PER_CHAT);
    }

    /// The chat's opened files, most recent first.
    pub(super) fn recent_files(&self, chat_id: &str, cx: &App) -> impl Iterator<Item = &String> {
        self.chat
            .recent_files
            .get(&self.panel_cache_key(chat_id, cx))
            .into_iter()
            .flatten()
    }
}

/// Allocate a real column to Files, reducing its preferred width before the
/// chat or surface minima. The shell fit policy hides a whole column when its
/// minimum cannot fit, so no settled column is rendered as a sliver.
#[derive(Debug, Clone, Copy, PartialEq)]
struct FilesPanelLayout {
    width: f32,
    surface_max: f32,
}

/// `surface_reveal` is how far the surface host is open, from 0 to 1. Files
/// yields the host's minimum in step with its open/close tween rather than
/// all at once when the flag flips.
fn files_panel_layout(
    viewport: f32,
    sidebar: f32,
    preferred: f32,
    visible: f32,
    surface_reveal: f32,
    expanded: bool,
) -> FilesPanelLayout {
    let surfaces_open = surface_reveal > 0.0;
    let available = (viewport - sidebar).max(0.0);
    // Takeover gives the conversation's space to the surface host. It must
    // not also widen Files: that would move the seam before the right tween
    // has painted its first frame, and move it back again on reversal.
    let surface_chat_min = if surfaces_open && expanded {
        0.0
    } else {
        CHAT_PANEL_MIN
    };
    let surface_min = RIGHT_PANE_MIN * surface_reveal.clamp(0.0, 1.0);
    let max_width = if preferred > 0.0 {
        (available - CHAT_PANEL_MIN - surface_min).max(0.0)
    } else {
        0.0
    };
    let width = visible.max(0.0).min(max_width);
    FilesPanelLayout {
        width,
        surface_max: right_pane_max_width(viewport - width, sidebar, surface_chat_min),
    }
}

impl ChatSurface {
    pub(super) fn files_column_open(&self, cx: &App) -> bool {
        matches!(self.chrome.route, Route::Chat)
            && !self.chat.active_chat.is_empty()
            && self.chat.panels.get(&self.panel_key(cx)).files_open
    }

    fn files_layout(&self, visible: f32, cx: &App) -> FilesPanelLayout {
        let fit = self.horizontal_fit();
        files_panel_layout(
            self.chrome.viewport_width,
            self.sidebar_now(),
            if fit.files && (self.files_column_open(cx) || self.tween_active(self.chat.files_tween))
            {
                self.chrome.settings.files_panel_width
            } else {
                0.0
            },
            if fit.files { visible } else { 0.0 },
            if fit.right {
                self.right_reveal()
            } else {
                // A host the fit is hiding still occupies its exit width.
                self.fit_exit_width(1)
                    .map_or(0.0, |width| (width / RIGHT_PANE_MIN).clamp(0.0, 1.0))
            },
            self.chat.right_pane_expanded && fit.right,
        )
    }

    /// How far the surface host is open: its open/close tween's progress,
    /// 1 at rest while open. Width-only tweens between open sizes stay at 1.
    fn right_reveal(&self) -> f32 {
        // What the host actually occupies, up to its minimum: continuous
        // through reversals, which restart the tween from a partial width.
        match self
            .chat
            .right_tween
            .filter(|tween| self.tween_active(Some(*tween)))
        {
            Some(tween) => {
                (self.eval_tween(Some(tween), tween.to) / RIGHT_PANE_MIN).clamp(0.0, 1.0)
            }
            None => 1.0,
        }
    }

    pub(super) fn files_target(&self, cx: &App) -> f32 {
        self.files_layout(
            if self.files_column_open(cx) {
                self.chrome.settings.files_panel_width
            } else {
                0.0
            },
            cx,
        )
        .width
    }

    pub(super) fn files_visible_width(&self, cx: &App) -> f32 {
        if !matches!(self.chrome.route, Route::Chat) || self.chat.active_chat.is_empty() {
            return 0.0;
        }
        if !self.horizontal_fit().files
            && let Some(exiting) = self.fit_exit_width(2)
        {
            // Exits clamp in layout order so the columns never overflow.
            return exiting.min((self.chrome.viewport_width - self.sidebar_now()).max(0.0));
        }
        self.files_layout(
            self.ease_toward(self.chat.files_tween, self.files_target(cx)),
            cx,
        )
        .width
    }

    pub(super) fn files_reserved_width(&self, cx: &App) -> f32 {
        self.files_visible_width(cx)
    }

    /// Files' width once every running open/close has landed. Initial surface
    /// targets use this allocation; painted widths follow the live layout.
    pub(super) fn files_settled_width(&self, cx: &App) -> f32 {
        let (fit, sidebar) = self.settled_fit();
        self.files_width_for(fit, sidebar, cx)
    }

    /// Files' width for a given fit and sidebar width: its own width, as far
    /// as the conversation and the surface host's minimums leave room.
    pub(super) fn files_width_for(&self, fit: HorizontalPanelFit, sidebar: f32, cx: &App) -> f32 {
        let preferred = if fit.files && self.files_column_open(cx) {
            self.chrome.settings.files_panel_width
        } else {
            0.0
        };
        let right = fit.right && self.right_pane_open(cx);
        files_panel_layout(
            self.chrome.viewport_width,
            sidebar,
            preferred,
            preferred,
            if right { 1.0 } else { 0.0 },
            self.chat.right_pane_expanded && right,
        )
        .width
    }

    pub(super) fn surface_max_width(&self, cx: &App) -> f32 {
        self.files_layout(self.files_visible_width(cx), cx)
            .surface_max
    }

    pub(super) fn right_visible_width(&self, cx: &App) -> f32 {
        if !self.horizontal_fit().right {
            let available =
                (self.chrome.viewport_width - self.sidebar_now() - self.files_visible_width(cx))
                    .max(0.0);
            return self
                .fit_exit_width(1)
                .map_or(0.0, |width| width.min(available));
        }
        let available =
            (self.chrome.viewport_width - self.sidebar_now() - self.files_visible_width(cx))
                .max(0.0);
        // Leaving takeover returns the conversation's width over the same
        // tween. Applying its settled minimum here jumps the seam by 300px
        // before that first frame (and breaks mid-flight reversals).
        let max = if self.tween_active(self.chat.main_takeover_tween) {
            available
        } else {
            self.surface_max_width(cx)
        };
        self.right_now(max, cx).min(available)
    }

    pub(super) fn files_content_width(&self, cx: &App) -> f32 {
        self.column_content_width(
            (2, self.horizontal_fit().files),
            self.chat.files_tween,
            self.chat.files_content_tween,
            self.files_target(cx),
        )
    }

    /// Ease Files from what it painted (`from`, its content laid out at
    /// `content`) to `to`, both read before the action changed anything.
    pub(super) fn transition_files(&mut self, from: f32, content: f32, to: f32) {
        let (content_from, content_to) = panel_content_tween(content, from, to);
        let mask = self.panel_tween(from, to);
        self.chat.files_tween = Some(mask);
        self.chat.files_content_tween = Some(WidthTween {
            from: content_from,
            to: content_to,
            ..mask
        });
    }

    pub(super) fn accepts_file_navigation(
        &self,
        owner: &str,
        source: &Entity<FilesSurface>,
        cx: &App,
    ) -> bool {
        matches!(self.chrome.route, Route::Chat)
            && self.panel_key(cx) == owner
            && source.read(cx).is_current_target(cx)
    }

    pub(super) fn prune_file_explorers(&mut self, cx: &mut Context<Self>) {
        let state = self.source().read(cx);
        if !state.chats_synced {
            return;
        }
        let prefix = self.current_panel_cache_prefix(cx);
        let mut live = state
            .chats
            .iter()
            .map(|chat| format!("{prefix}{}", chat.thread_id()))
            .collect::<std::collections::HashSet<_>>();
        for view in self
            .chat
            .cloud_tabs
            .conversations()
            .iter()
            .chain(self.chat.front.cloud())
        {
            live.insert(format!(
                "{prefix}{}",
                super::front_conversation::cloud_panel_key(&view.read(cx).target)
            ));
        }
        // Hidden profile editors retain their drafts; they are never rebound to
        // the foreground AppState and cannot be found through its panel keys.
        for key in self
            .chat
            .files
            .keys()
            .filter(|key| key.starts_with(&prefix) && !live.contains(*key))
        {
            self.chat
                .panels
                .update(key, |panels| panels.files_open = false);
        }
        self.chat
            .files
            .retain(|key, _| !key.starts_with(&prefix) || live.contains(key));
        self.chat
            .files_subs
            .retain(|key, _| !key.starts_with(&prefix) || live.contains(key));
    }

    /// Keep the tree's selection on the file tab the main area shows.
    pub(super) fn sync_explorer_selection(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.active_main_file(cx) else {
            return;
        };
        let Some(path) = self.chat.file_surface_paths.get(&id).cloned() else {
            return;
        };
        if let Some(files) = self.chat.files.get(&self.panel_key(cx)).cloned() {
            files.update(cx, |files, cx| files.reveal_file(path, cx));
        }
    }

    /// Whether the right pane shows the Files tab.
    pub(super) fn files_tab_shown(&self, cx: &App) -> bool {
        self.right_pane_open(cx) && self.resolved_right_active(cx) == RightSurface::Files
    }

    /// The current chat's tree, built on first use or after
    /// [`Self::prune_file_explorers`] dropped it. `None` on the new-session
    /// canvas and while a cloud conversation is still connecting.
    pub(super) fn files_explorer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<FilesSurface>> {
        if self
            .chat
            .front
            .cloud()
            .is_some_and(|view| !view.read(cx).ready(cx))
        {
            return None;
        }
        if self.chat.active_chat.is_empty() {
            return None;
        }
        let key = self.panel_key(cx);
        if !self.chat.files.contains_key(&key) {
            let files = cx.new(|cx| {
                FilesSurface::new_explorer(
                    self.conversation_state(cx),
                    self.chat.active_chat.clone(),
                    self.chrome.settings.files_show_all,
                    cx,
                )
            });
            let owner = key.clone();
            let sub = cx.subscribe_in(
                &files,
                window,
                move |this: &mut Self, source, event, window, cx| {
                    if !source.read(cx).profile_matches(cx) {
                        return;
                    }
                    match event {
                        FilesEvent::HoldMutation { origin, paths } => {
                            let surfaces = this
                                .chat
                                .files
                                .values()
                                .chain(this.chat.file_surfaces.values())
                                .filter(|s| s.read(cx).shares_workspace(origin))
                                .cloned()
                                .collect::<Vec<_>>();
                            for surface in surfaces {
                                surface
                                    .update(cx, |files, cx| files.hold_mutation(paths.clone(), cx));
                            }
                        }
                        FilesEvent::AddToChat {
                            path,
                            is_directory,
                            origin,
                        } => {
                            let payload = WorkspacePathDrag::new(path.clone(), *is_directory)
                                .with_origin(
                                    Some(origin.clone()),
                                    crate::files::WorkspacePathSource::Tree,
                                    None,
                                );
                            let composer = this.chat.composer().clone();
                            this.attach_workspace_drag(&payload, &composer, window, cx);
                        }
                        FilesEvent::Mutate(intent)
                            if this.accepts_file_navigation(&owner, &source, cx) =>
                        {
                            this.start_file_mutation(source.clone(), intent.clone(), cx);
                        }
                        FilesEvent::MutateMany(intents)
                            if this.accepts_file_navigation(&owner, &source, cx) =>
                        {
                            this.start_file_mutations(source.clone(), intents.clone(), cx);
                        }
                        FilesEvent::OpenFile(path)
                            if this.accepts_file_navigation(&owner, &source, cx) =>
                        {
                            this.add_file_surface(path.clone(), window, cx);
                        }
                        FilesEvent::OpenIn { path, target } => {
                            this.open_path_in(
                                target.clone(),
                                path.to_string_lossy().into_owned(),
                                cx,
                            );
                        }
                        FilesEvent::OpenWebLink(activation) => {
                            if let crate::markdown::render::LinkOutcome::External(url) =
                                this.activate_session_link(activation, window, cx)
                            {
                                cx.open_url(&url);
                            }
                        }
                        FilesEvent::ShowAllFilesChanged(show_all) => {
                            this.set_files_show_all(*show_all, cx)
                        }
                        _ => cx.notify(),
                    }
                },
            );
            self.chat.files.insert(key.clone(), files);
            self.chat.files_subs.insert(key.clone(), sub);
        }
        self.chat.files.get(&key).cloned()
    }

    pub(super) fn add_files_surface(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(files) = self.files_explorer(window, cx) else {
            return;
        };
        let key = self.panel_key(cx);
        push_unique_right_surface(
            self.chat.right_tabs.entry(key.clone()).or_default(),
            RightSurface::Files,
        );
        self.set_surfaces_open(true, cx);
        self.set_right_active(RightSurface::Files, cx);
        files.update(cx, |files, cx| {
            files.ensure_loaded(cx);
            files.focus_explorer(window, cx);
        });
        self.chat
            .composer()
            .update(cx, |composer, _| composer.focus_pending = false);
        cx.notify();
    }

    /// Close the Files tab (the tree keeps its state for the next open).
    #[cfg(feature = "browser-fixture")]
    pub(super) fn close_files_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let has_tab = self
            .chat
            .right_tabs
            .get(&self.panel_key(cx))
            .is_some_and(|tabs| tabs.contains(&RightSurface::Files));
        if has_tab {
            self.close_right_surface(RightSurface::Files, window, cx);
        }
    }

    /// The Files shortcut: show the tree, or hide the pane while the tree is
    /// what it shows.
    pub(super) fn toggle_files_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.files_tab_shown(cx) && self.horizontal_fit().right {
            self.set_surfaces_open(false, cx);
            window.focus(&self.chat.composer().focus_handle(cx), cx);
            cx.notify();
            return;
        }
        self.add_panel_choice(panel_menu::PanelChoice::Files, window, cx);
    }
}

#[cfg(all(test, target_os = "linux"))]
#[path = "files_panel_workspace_tests.rs"]
mod workspace_tests;

/// The window's calls into its chat area (see `Shell::with_chat`).
impl Shell {
    pub(super) fn add_files_surface(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.with_chat(cx, |chat, cx| chat.add_files_surface(window, cx))
    }

    pub(super) fn files_reserved_width(&self, cx: &App) -> f32 {
        self.chat_surface.read(cx).files_reserved_width(cx)
    }

    pub(super) fn files_visible_width(&self, cx: &App) -> f32 {
        self.chat_surface.read(cx).files_visible_width(cx)
    }

    pub(super) fn prune_file_explorers(&mut self, cx: &mut Context<Self>) {
        self.with_chat(cx, |chat, cx| chat.prune_file_explorers(cx))
    }

    pub(super) fn right_visible_width(&self, cx: &App) -> f32 {
        self.chat_surface.read(cx).right_visible_width(cx)
    }

    pub(super) fn surface_max_width(&self, cx: &App) -> f32 {
        self.chat_surface.read(cx).surface_max_width(cx)
    }

    pub(super) fn toggle_files_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.with_chat(cx, |chat, cx| chat.toggle_files_panel(window, cx))
    }
}

/// The window's calls into its chat area (see `Shell::with_chat`).
impl Shell {
    #[cfg(test)]
    pub(super) fn files_tab_shown(&self, cx: &App) -> bool {
        self.chat_surface.read(cx).files_tab_shown(cx)
    }
}
