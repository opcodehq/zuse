//! Panel layout policy: which columns fit the window, how the open ones
//! share its width, and the motion between arrangements.
use super::*;

/// A panel's content tween for a mask running `from → to`, given the content
/// width laid out now. Opening from closed lays out at the destination and
/// closing keeps the current layout, so the mask never reflows what it
/// uncovers; a reversal between two open widths eases the layout to the
/// destination instead of snapping to it on the last frame.
pub(super) fn panel_content_tween(current: f32, from: f32, to: f32) -> (f32, f32) {
    if from < 0.5 {
        (to, to)
    } else if to < 0.5 {
        let width = current.max(from);
        (width, width)
    } else {
        (current.max(from), to)
    }
}

/// What the Files and surface host columns paint, read before an action
/// changes anything so the panels that stay open can ease from there.
#[derive(Debug, Clone, Copy)]
pub(super) struct PaintedPanels {
    pub(super) files: f32,
    pub(super) right: f32,
    /// The width the surface host's content lays out at.
    pub(super) right_content: f32,
    /// The width Files' content lays out at.
    pub(super) files_content: f32,
    /// The width the conversation's content lays out at.
    pub(super) conversation_content: f32,
}

/// The columns beside the conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AuxiliaryPanel {
    Sidebar,
    Right,
    Files,
}

/// Responsive visibility is separate from each panel's open flag. A hidden
/// panel keeps its tabs and width preference and returns when space permits.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct HorizontalPanelFit {
    pub(super) sidebar: bool,
    pub(super) right: bool,
    pub(super) files: bool,
    pub(super) sidebar_limit: f32,
}

/// Everything [`horizontal_panel_fit`] reads, in its argument order.
pub(super) type FitInputs = (f32, f32, (bool, u64), (bool, u64), (bool, u64), bool);

pub(super) fn horizontal_panel_fit(
    viewport: f32,
    sidebar_width: f32,
    sidebar: (bool, u64),
    right: (bool, u64),
    files: (bool, u64),
    expanded: bool,
) -> HorizontalPanelFit {
    let mut visible = [
        (AuxiliaryPanel::Sidebar, sidebar.0, sidebar.1),
        (AuxiliaryPanel::Right, right.0, right.1),
        (AuxiliaryPanel::Files, files.0, files.1),
    ];
    let viewport = viewport.max(0.0);
    // Takeover only spends the conversation's width on the right pane. Keep
    // the ordinary fit for the other columns so expansion cannot resurrect a
    // hidden panel or widen a sidebar whose preferred width was squeezed.
    // Below the chat + right minima, the right pane alone may still take over.
    let narrow_takeover = expanded && right.0 && viewport < CHAT_PANEL_MIN + RIGHT_PANE_MIN;
    if narrow_takeover {
        visible[0].1 = false;
        visible[2].1 = false;
    }
    loop {
        let sidebar_open = visible[0].1;
        let right_open = visible[1].1;
        let files_open = visible[2].1;
        let chat_floor = if right_open && narrow_takeover {
            0.0
        } else {
            CHAT_PANEL_MIN
        };
        let minimum = chat_floor
            + if sidebar_open { SIDEBAR_MIN } else { 0.0 }
            + if right_open { RIGHT_PANE_MIN } else { 0.0 }
            + if files_open { FILES_PANEL_MIN } else { 0.0 };
        if minimum <= viewport {
            return HorizontalPanelFit {
                sidebar: sidebar_open,
                right: right_open,
                files: files_open,
                sidebar_limit: if sidebar_open {
                    (viewport
                        - chat_floor
                        - if right_open { RIGHT_PANE_MIN } else { 0.0 }
                        - if files_open { FILES_PANEL_MIN } else { 0.0 })
                    .min(sidebar_width)
                } else {
                    0.0
                },
            };
        }
        // Takeover is the user's explicit choice to give the surface the
        // conversation's space. Evict the other columns before that surface.
        let victim = visible
            .iter()
            .enumerate()
            .filter(|(_, (_, open, _))| *open)
            .min_by_key(|(_, (panel, _, opened_at))| {
                (expanded && *panel == AuxiliaryPanel::Right, *opened_at)
            })
            .map(|(index, _)| index);
        let Some(victim) = victim else {
            return HorizontalPanelFit {
                sidebar: false,
                right: false,
                files: false,
                sidebar_limit: 0.0,
            };
        };
        visible[victim].1 = false;
    }
}

impl ChatSurface {
    /// Navigation and direct window resizing discard the departing allocation.
    pub(super) fn clear_panel_transitions(&mut self) {
        self.chat.files_tween = None;
        self.chat.files_content_tween = None;
        self.chat.right_tween = None;
        self.chat.right_content_tween = None;
        self.chat.main_takeover_tween = None;
    }

    /// Which columns the window has room for this frame. A closing column
    /// keeps its slot until its mask is gone.
    pub(super) fn horizontal_fit(&self) -> HorizontalPanelFit {
        self.fit(true)
    }

    /// The fit once every running close has landed, and the sidebar's width
    /// in it.
    pub(super) fn settled_fit(&self) -> (HorizontalPanelFit, f32) {
        let fit = self.fit(false);
        let sidebar = if fit.sidebar && !self.chrome.settings.sidebar_collapsed {
            fit.sidebar_limit
        } else {
            0.0
        };
        (fit, sidebar)
    }

    /// `closing: false` is the fit once every running close has landed.
    fn fit(&self, closing: bool) -> HorizontalPanelFit {
        if !matches!(self.chrome.route, Route::Chat) {
            return HorizontalPanelFit {
                sidebar: !self.chrome.settings.sidebar_collapsed,
                right: false,
                files: false,
                sidebar_limit: self.chrome.settings.sidebar_width,
            };
        }
        // A closing column keeps its slot while it still paints: one the fit
        // had already hidden closes from zero and claims nothing.
        let (right, files, expanded) = self.column_fit_inputs(closing);
        let sidebar_present = !self.chrome.settings.sidebar_collapsed
            || (closing
                && self
                    .chrome
                    .sidebar_tween
                    .is_some_and(|tween| self.tween_active(Some(tween)) && tween.from > 0.5));
        let inputs: FitInputs = (
            self.chrome.viewport_width,
            self.chrome.settings.sidebar_width,
            (sidebar_present, self.chrome.sidebar_opened_at),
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

    /// Follow the window fit from frame to frame. A column the fit newly
    /// hides eases out from the width it last painted, and one it brings
    /// back returns from zero. Closing columns keep their own tween and fit
    /// slot until their mask is gone, so a returning neighbour never jumps
    /// into their space mid-close. The window follows the sidebar's column
    /// (`Shell::track_sidebar_fit`); this follows the right pane and Files.
    pub(super) fn track_horizontal_fit(&mut self, cx: &App) {
        self.chat.active_panel_key = self.panel_key(cx);
        if !matches!(self.chrome.route, Route::Chat) {
            self.painted_columns = None;
            return;
        }
        let fit = self.horizontal_fit();
        let previous = self
            .painted_columns
            .as_ref()
            .filter(|(chat, ..)| *chat == self.chat.active_chat)
            .map(|(_, fit, columns)| (*fit, *columns));
        // A live window resize or divider drag is direct manipulation: a
        // column the fit hides or brings back follows the window edge or the
        // pointer at once instead of easing behind it.
        let direct = self.chrome.viewport_resized || self.chrome.pane_resize_dragging.is_some();
        if direct {
            self.fit_exits = [None; 3];
        }
        if let Some((previous, painted)) = previous.filter(|_| !direct) {
            // Closing columns count too: the fit may hide one mid-close.
            let panels = self.chat.panels.get(&self.chat.active_panel_key);
            let open = [
                false,
                panels.changes_open || self.tween_active(self.chat.right_tween),
                panels.files_open || self.tween_active(self.chat.files_tween),
            ];
            let was = [previous.sidebar, previous.right, previous.files];
            let now = [fit.sidebar, fit.right, fit.files];
            for column in 1..3 {
                if now[column] {
                    self.fit_exits[column] = None;
                } else if was[column] && open[column] && painted[column].0 > 0.5 {
                    let (width, content) = painted[column];
                    self.fit_exits[column] = Some((self.panel_tween(width, 0.0), content));
                }
            }
            // A column the fit shows again returns from what it painted last
            // frame, toward its live target: its own tween, if any, was
            // heading for a target the fit had just zeroed. One the user just
            // opened already runs its own open tween; keep it.
            let opening = [self.chat.right_tween, self.chat.files_tween].map(|tween| {
                tween.is_some_and(|tween| self.tween_active(Some(tween)) && tween.to > 0.5)
            });
            if fit.right && !previous.right && panels.changes_open && !opening[0] {
                let tween = self.panel_tween(painted[1].0, self.right_settled_target(cx));
                let (from, to) = panel_content_tween(painted[1].1, tween.from, tween.to);
                self.chat.right_tween = Some(tween);
                self.chat.right_content_tween = Some(WidthTween { from, to, ..tween });
            }
            if fit.files && !previous.files && panels.files_open && !opening[1] {
                let (width, content) = painted[2];
                self.transition_files(width, content, self.files_settled_width(cx));
            }
        }
        // Measuring is not drawing: leave frame scheduling to the columns
        // that actually paint this frame.
        let animating = self.motion_active.get();
        let columns = [
            (self.sidebar_now(), fit.sidebar_limit),
            (
                self.right_visible_width(cx),
                self.right_content_width(self.right_target(cx)),
            ),
            (self.files_visible_width(cx), self.files_content_width(cx)),
        ];
        self.motion_active.set(animating);
        match &mut self.painted_columns {
            Some((chat, painted_fit, painted)) if *chat == self.chat.active_chat => {
                (*painted_fit, *painted) = (fit, columns);
            }
            slot => *slot = Some((self.chat.active_chat.clone(), fit, columns)),
        }
    }

    /// Width of a column the fit hid mid-flight, while its exit runs.
    pub(super) fn fit_exit_width(&self, column: usize) -> Option<f32> {
        self.fit_exits[column]
            .filter(|(exit, _)| self.tween_active(Some(*exit)))
            .map(|(exit, _)| self.eval_tween(Some(exit), 0.0))
    }

    /// The width a fit-hidden column keeps laying out at while it exits.
    pub(super) fn fit_exit_content(&self, column: usize) -> Option<f32> {
        self.fit_exits[column]
            .filter(|(exit, _)| self.tween_active(Some(*exit)))
            .map(|(_, content)| content)
    }
}

impl Shell {
    /// The width the sidebar lays its content out at: the fit's allowance,
    /// or what it had while the fit slides it out. Below the saved width
    /// when the window squeezes it.
    pub(super) fn sidebar_content_width(&self, cx: &App) -> f32 {
        self.sidebar_exit_content()
            .unwrap_or(self.horizontal_fit(cx).sidebar_limit)
    }

    /// Follow the sidebar's column in the window fit from frame to frame,
    /// as `ChatSurface::track_horizontal_fit` follows the chat area's.
    pub(super) fn track_sidebar_fit(&mut self, cx: &App) {
        if !matches!(self.route, Route::Chat) {
            self.painted_columns = None;
            return;
        }
        let fit = self.horizontal_fit(cx);
        let active_chat = self.chat(cx).active_chat.clone();
        let previous = self
            .painted_columns
            .as_ref()
            .filter(|(chat, ..)| *chat == active_chat)
            .map(|(_, fit, columns)| (*fit, columns[0]));
        // A live window resize or divider drag is direct manipulation: the
        // sidebar's allowance follows the window edge or the pointer.
        let direct = self.viewport_resized || self.pane_resize_dragging.is_some();
        if direct {
            self.fit_exits = [None; 3];
            if self
                .sidebar_tween
                .is_some_and(|tween| tween.from > 0.5 && tween.to > 0.5)
            {
                self.sidebar_tween = None;
            }
        }
        if let Some((previous, painted)) = previous.filter(|_| !direct) {
            let open = !self.settings.sidebar_collapsed || self.tween_active(self.sidebar_tween);
            if fit.sidebar {
                self.fit_exits[0] = None;
            } else if previous.sidebar && open && painted.0 > 0.5 {
                self.fit_exits[0] = Some((self.panel_tween(painted.0, 0.0), painted.1));
            }
            let opening = self
                .sidebar_tween
                .is_some_and(|tween| self.tween_active(Some(tween)) && tween.to > 0.5);
            if fit.sidebar && !previous.sidebar && !self.settings.sidebar_collapsed && !opening {
                self.sidebar_tween = Some(self.panel_tween(painted.0, fit.sidebar_limit));
            }
            // A neighbour opening or closing can squeeze or release an open
            // sidebar. Ease it between the two limits alongside that panel.
            let sidebar_closing = self
                .sidebar_tween
                .is_some_and(|tween| self.tween_active(Some(tween)) && tween.to <= 0.0);
            if fit.sidebar
                && previous.sidebar
                && !self.settings.sidebar_collapsed
                && !sidebar_closing
                && (fit.sidebar_limit - previous.sidebar_limit).abs() > 0.5
            {
                // Retarget from the painted width, including mid-flight.
                let from = self
                    .eval_tween(self.sidebar_tween, previous.sidebar_limit)
                    .min(self.sidebar_tween_limit(previous.sidebar_limit));
                self.sidebar_tween = Some(self.panel_tween(from, fit.sidebar_limit));
            }
        }
        let animating = self.motion_active.get();
        let column = (
            self.sidebar_now(cx),
            self.sidebar_exit_content().unwrap_or(fit.sidebar_limit),
        );
        self.motion_active.set(animating);
        match &mut self.painted_columns {
            Some((chat, painted_fit, painted)) if *chat == active_chat => {
                *painted_fit = fit;
                painted[0] = column;
            }
            slot => *slot = Some((active_chat, fit, [column, (0.0, 0.0), (0.0, 0.0)])),
        }
    }
}

impl ChatSurface {
    pub(super) fn painted_panels(&self, cx: &App) -> PaintedPanels {
        let right = self.right_visible_width(cx);
        PaintedPanels {
            files: self.files_visible_width(cx),
            files_content: self.files_content_width(cx),
            right,
            right_content: self.right_content_width(self.right_target(cx)),
            conversation_content: self.main_content_width(self.main_target_width(right, cx), cx),
        }
    }

    /// Opening or closing a panel retains the preferred surface width.
    /// A surface host that stays open eases from `before`
    /// to its new share; `skip` is the panel the caller is opening or
    /// closing, which runs its own tween.
    pub(super) fn resplit_panels(
        &mut self,
        before: PaintedPanels,
        skip: Option<AuxiliaryPanel>,
        cx: &App,
    ) {
        let right_open = self.right_pane_open(cx) && !self.chat.right_pane_expanded;
        let takeover_running = self.tween_active(self.chat.main_takeover_tween);
        // Files keeps its own width, but a window too narrow for it beside the
        // conversation and the surface host squeezes it; ease that change too.
        // A resting column resizes, so its content follows. One already
        // opening, closing or returning keeps its reveal.
        let files_to = self.files_settled_width(cx);
        if self.files_column_open(cx)
            && skip != Some(AuxiliaryPanel::Files)
            && (files_to - before.files).abs() > 0.5
        {
            let resting = !self.tween_active(self.chat.files_tween);
            self.transition_files(before.files, before.files_content, files_to);
            if resting {
                self.chat.files_content_tween = None;
            }
        }
        let right_to = self.right_settled_target(cx);
        if right_open
            && skip != Some(AuxiliaryPanel::Right)
            && (right_to - before.right).abs() > 0.5
        {
            let resting = !self.tween_active(self.chat.right_tween);
            let tween = self.panel_tween(before.right, right_to);
            self.chat.right_tween = Some(tween);
            self.chat.right_content_tween = (!resting).then(|| {
                let (from, to) = panel_content_tween(before.right_content, before.right, right_to);
                WidthTween { from, to, ..tween }
            });
        }
        // A full-screen entry or exit still running restarts with the pane,
        // from the conversation's current layout, so it lands when they do.
        if takeover_running {
            let mut tween = self.panel_tween(before.conversation_content, 0.0);
            if let Some(pane) = self
                .chat
                .right_tween
                .filter(|pane| self.tween_active(Some(*pane)))
            {
                tween.duration = pane.duration;
            }
            self.chat.main_takeover_tween = Some(tween);
        }
    }
}

impl Shell {
    /// Double-clicking a seam restores the default layout, easing from what
    /// is on screen: the sidebar's or Files' seam brings that tool back to
    /// its default width, and the surface host returns to its default width.
    pub(super) fn reset_panel_widths(&mut self, seam: PaneResizeKind, cx: &mut Context<Self>) {
        let before = self.painted_panels(cx);
        match seam {
            PaneResizeKind::Sidebar => {
                let from = self.sidebar_now(cx);
                self.settings.sidebar_width = SIDEBAR_DEFAULT;
                self.sidebar_edge_bounce = None;
                self.sidebar_tween = Some(self.panel_tween(from, self.sidebar_target(cx)));
            }
            PaneResizeKind::Right | PaneResizeKind::Terminal | PaneResizeKind::PullRequests => {}
        }
        self.settings.right_pane_width = crate::settings::RIGHT_PANE_DEFAULT;
        self.chat_surface
            .update(cx, |chat, _| chat.chat.right_edge_bounce = None);
        self.resplit_panels(before, None, cx);
    }
}

impl ChatSurface {
    /// A panel the window fit hides is open but off screen. Asking for it
    /// again ranks it most recent; when that brings it back, the next frame
    /// returns it from what it paints (see
    /// [`Self::track_horizontal_fit`]). True when it came back.
    pub(super) fn promote_hidden_panel(
        &mut self,
        panel: AuxiliaryPanel,
        cx: &mut Context<Self>,
    ) -> bool {
        let shown = |fit: HorizontalPanelFit| match panel {
            AuxiliaryPanel::Sidebar => fit.sidebar,
            AuxiliaryPanel::Right => fit.right,
            AuxiliaryPanel::Files => fit.files,
        };
        if shown(self.horizontal_fit()) {
            return false;
        }
        let before = self.painted_panels(cx);
        let key = self.panel_key(cx);
        let rank = (
            self.chat.panel_open_sequence,
            self.panel_opened_at(panel, &key),
        );
        self.record_panel_open(panel, &key, cx);
        if !shown(self.horizontal_fit()) {
            // Still hidden: the caller closes it instead, so keep its rank.
            self.chat.panel_open_sequence = rank.0;
            self.set_panel_opened_at(panel, &key, rank.1, cx);
            return false;
        }
        self.resplit_panels(before, Some(panel), cx);
        cx.notify();
        true
    }

    pub(super) fn record_panel_open(
        &mut self,
        panel: AuxiliaryPanel,
        key: &str,
        cx: &mut Context<Self>,
    ) {
        self.chat.panel_open_sequence += 1;
        self.set_panel_opened_at(panel, key, self.chat.panel_open_sequence, cx);
    }

    fn panel_opened_at(&self, panel: AuxiliaryPanel, key: &str) -> u64 {
        let panels = self.chat.panels.get(key);
        match panel {
            AuxiliaryPanel::Sidebar => self.chrome.sidebar_opened_at,
            AuxiliaryPanel::Right => panels.changes_opened_at,
            AuxiliaryPanel::Files => panels.files_opened_at,
        }
    }
}

impl ChatSurface {
    /// The sidebar's rank is the window's: it changes here at once and on
    /// the window when this update ends.
    fn set_panel_opened_at(
        &mut self,
        panel: AuxiliaryPanel,
        key: &str,
        opened_at: u64,
        cx: &mut Context<Self>,
    ) {
        match panel {
            AuxiliaryPanel::Sidebar => {
                std::rc::Rc::make_mut(&mut self.chrome).sidebar_opened_at = opened_at;
                self.defer_root(cx, move |shell, _| shell.sidebar_opened_at = opened_at);
            }
            AuxiliaryPanel::Right => self
                .chat
                .panels
                .update(key, |panels| panels.changes_opened_at = opened_at),
            AuxiliaryPanel::Files => self
                .chat
                .panels
                .update(key, |panels| panels.files_opened_at = opened_at),
        }
    }
}

impl Shell {
    /// A running sidebar tween may start above a limit that just dropped; it
    /// eases down to that limit rather than being cut on its first frame.
    pub(super) fn sidebar_tween_limit(&self, limit: f32) -> f32 {
        self.sidebar_tween
            .filter(|tween| self.tween_active(Some(*tween)))
            .map_or(limit, |tween| {
                limit.max(tween.from.min(self.settings.sidebar_width))
            })
    }
}

impl ChatSurface {
    pub(super) fn main_target_width(&self, right_width: f32, cx: &App) -> f32 {
        // The flex column follows the visible sidebar, not its destination.
        // Sizing the composer from sidebar_target() made it overflow that
        // column while the sidebar closed beside an open right pane.
        conversation_width(
            self.chrome.viewport_width
                - self.files_reserved_width(cx)
                - 2. * self.workspace_gutter(),
            self.sidebar_now(),
            right_width,
        )
    }

    pub(super) fn main_takeover_active(&self) -> bool {
        (self.chat.right_pane_expanded && self.horizontal_fit().right)
            || self.tween_active(self.chat.main_takeover_tween)
    }

    /// Takeover clips the conversation; it must not reflow the composer behind
    /// the mask, including after expansion settles and during reversals.
    pub(super) fn main_content_width(&self, target: f32, cx: &App) -> f32 {
        if self.main_takeover_active() {
            let available = (self.chrome.viewport_width
                - self.files_reserved_width(cx)
                - self.sidebar_now()
                - 2. * self.workspace_gutter())
            .max(0.0);
            let retained = self
                .chat
                .main_takeover_tween
                .map(|tween| {
                    if self.chat.right_pane_expanded {
                        tween.from
                    } else {
                        // Return from the captured width to where the
                        // conversation will rest, which a panel opening or
                        // closing meanwhile may have moved.
                        let settled = conversation_width(
                            self.chrome.viewport_width
                                - self.files_settled_width(cx)
                                - 2. * self.workspace_gutter(),
                            self.sidebar_target(),
                            self.right_settled_target(cx),
                        );
                        self.ease_toward(Some(tween), settled)
                    }
                })
                .unwrap_or_else(|| {
                    // Returning to an expanded chat or resizing clears the tween.
                    // Reconstruct its ordinary conversation geometry, never zero.
                    let right = self
                        .chrome
                        .settings
                        .right_pane_width
                        .min((available - CHAT_PANEL_MIN).max(0.0));
                    (available - right).max(0.0)
                });
            retained.max(target).min(available)
        } else {
            target
        }
    }

    pub(super) fn right_content_width(&self, target: f32) -> f32 {
        self.column_content_width(
            (1, self.horizontal_fit().right),
            self.chat.right_tween,
            self.chat.right_content_tween,
            target,
        )
    }

    /// The width a column lays its content out at while its mask eases
    /// toward `target`. `column` is its fit slot and whether the fit shows
    /// it. Shared by the surface host and Files, so a reversal behaves the
    /// same in both.
    pub(super) fn column_content_width(
        &self,
        (column, shown): (usize, bool),
        mask: Option<WidthTween>,
        content: Option<WidthTween>,
        target: f32,
    ) -> f32 {
        if !shown && let Some(width) = self.fit_exit_content(column) {
            return width;
        }
        let content =
            content.filter(|content| mask.is_some_and(|mask| mask.started == content.started));
        // A resize between two open widths (a re-split) has no content tween:
        // the content follows the column instead of relaying out twice.
        if content.is_none()
            && let Some((from, to)) = self.active_tween_endpoints(mask)
            && from > 0.5
            && to > 0.5
        {
            return self.ease_toward(mask, target);
        }
        // Content bound for the column's destination heads for where the
        // column is going now, like the column itself (see `right_now`).
        let moving = content
            .filter(|content| self.tween_active(Some(*content)))
            .map(|content| {
                if mask.is_some_and(|mask| mask.to == content.to) {
                    self.ease_toward(Some(content), target)
                } else {
                    self.eval_tween(Some(content), target)
                }
            });
        right_panel_content_width(target, self.active_tween_endpoints(mask), moving)
    }
}

impl Shell {
    /// Record this frame's window width. A change is direct manipulation:
    /// it drops width tweens so nothing lags the window edge. Preferred
    /// widths remain intact and are constrained by the available space.
    pub(super) fn observe_viewport_width(&mut self, viewport: f32, cx: &mut App) {
        self.viewport_resized = (self.viewport_width - viewport).abs() > 1.0;
        if self.viewport_resized {
            self.clear_panel_transitions(cx);
        }
        self.viewport_width = viewport;
    }
}

/// The window's calls into its chat area (see `Shell::with_chat`).
impl Shell {
    pub(super) fn main_content_width(&self, target: f32, cx: &App) -> f32 {
        self.chat_surface.read(cx).main_content_width(target, cx)
    }

    pub(super) fn main_target_width(&self, right_width: f32, cx: &App) -> f32 {
        self.chat_surface
            .read(cx)
            .main_target_width(right_width, cx)
    }

    pub(super) fn painted_panels(&self, cx: &App) -> PaintedPanels {
        self.chat_surface.read(cx).painted_panels(cx)
    }

    pub(super) fn promote_hidden_panel(
        &mut self,
        panel: AuxiliaryPanel,
        cx: &mut Context<Self>,
    ) -> bool {
        self.with_chat(cx, |chat, cx| chat.promote_hidden_panel(panel, cx))
    }
}
