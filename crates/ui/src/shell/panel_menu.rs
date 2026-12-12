//! What the right pane can add: the empty pane's launcher list and the tab
//! strip's `+` menu offer the same entries, in the same order.
use super::*;

/// One entry of the launcher and the `+` menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PanelChoice {
    Files,
    /// The conversation's linked pull requests.
    PullRequest,
    /// The review of the checkout's changes.
    Changes,
    Terminal,
    Browser,
    Desktop,
    Simulator,
    /// The commit graph. Offered from the `+` menu only.
    History,
}

impl PanelChoice {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Files => "Files",
            Self::PullRequest => "Pull requests",
            Self::Changes => "Diff",
            Self::Terminal => "Terminal",
            Self::Browser => "Browser",
            Self::Desktop => "Desktop",
            Self::Simulator => "Simulator",
            Self::History => "History",
        }
    }

    fn label_for_conversation(self, cloud: bool) -> &'static str {
        if self == Self::Terminal && cloud {
            "Cloud terminal"
        } else {
            self.label()
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Files => icons::FOLDER,
            Self::PullRequest => icons::PULL_REQUEST,
            Self::Changes => icons::GIT_COMPARE,
            Self::Terminal => icons::TERMINAL,
            Self::Browser => icons::GLOBE,
            Self::Desktop => icons::MONITOR,
            Self::Simulator => icons::SMARTPHONE,
            Self::History => icons::GIT_BRANCH,
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Files => "files",
            Self::PullRequest => "pull-request",
            Self::Changes => "changes",
            Self::Terminal => "terminal",
            Self::Browser => "browser",
            Self::Desktop => "desktop",
            Self::Simulator => "simulator",
            Self::History => "history",
        }
    }
}

/// Browser and Terminal lead the list, followed by project and review tools.
/// Singletons already open are left out, as is PR without a pull request and
/// the git entries outside a repository. History is available in the menu.
pub(super) fn panel_choices(
    files_open: bool,
    pull_request: Option<bool>,
    git: bool,
    review_open: bool,
    menu: bool,
) -> Vec<PanelChoice> {
    let mut choices = vec![PanelChoice::Browser, PanelChoice::Terminal];
    if !files_open {
        choices.push(PanelChoice::Files);
    }
    if git && !review_open {
        choices.push(PanelChoice::Changes);
    }
    if pull_request == Some(false) {
        choices.push(PanelChoice::PullRequest);
    }
    choices.push(PanelChoice::Simulator);
    if git && menu {
        choices.push(PanelChoice::History);
    }
    choices
}

/// A foreground panel request stays with the conversation that received it.
/// Dropping it cancels its watches and deadline when the user navigates away.
pub(super) struct PendingPanelChoice {
    view: Entity<cloud_conversation::CloudConversation>,
    choice: PanelChoice,
    expired: bool,
    _watches: [Subscription; 2],
    _timeout: Task<()>,
}

pub(super) struct RightPlusPrPicker {
    input: Entity<ComposerInput>,
    _subscription: Subscription,
}

impl ChatSurface {
    fn wait_for_panel_computer(&mut self, choice: PanelChoice, cx: &mut Context<Self>) -> bool {
        let Some(view) = self
            .chat
            .front
            .cloud()
            .cloned()
            .filter(|v| !v.read(cx).ready(cx))
        else {
            return false;
        };
        if self
            .chat
            .pending_panel_choice
            .as_ref()
            .is_some_and(|pending| pending.view == view)
        {
            self.chat.pending_panel_choice.as_mut().unwrap().choice = choice;
            cx.notify();
            return true;
        }
        let state = self.conversation_state(cx);
        let watches = [
            cx.observe(&view, |_, _, cx| cx.notify()),
            cx.observe(&state, |_, _, cx| cx.notify()),
        ];
        let timeout = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(180))
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(pending) = &mut this.chat.pending_panel_choice {
                    pending.expired = true;
                    cx.notify();
                }
            });
        });
        self.chat.pending_panel_choice = Some(PendingPanelChoice {
            view,
            choice,
            expired: false,
            _watches: watches,
            _timeout: timeout,
        });
        self.set_surfaces_open(true, cx);
        state.update(cx, |state, cx| state.request_cloud_wake(cx));
        cx.notify();
        true
    }

    pub(super) fn finish_pending_panel_choice(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pending) = &self.chat.pending_panel_choice else {
            return;
        };
        if self.chat.front.cloud() != Some(&pending.view)
            || !matches!(self.chrome.route, Route::Chat)
            || !self.right_pane_open(cx)
        {
            self.chat.pending_panel_choice = None;
            return;
        }
        if pending.view.read(cx).ready(cx) {
            let choice = self.chat.pending_panel_choice.take().unwrap().choice;
            self.add_panel_choice(choice, window, cx);
        } else if let Some(error) = self
            .conversation_state(cx)
            .read(cx)
            .cloud_computer
            .failure
            .clone()
        {
            self.chat.pending_panel_choice = None;
            crate::toast::error(cx, error);
        } else if pending.expired {
            self.chat.pending_panel_choice = None;
            crate::toast::error(
                cx,
                "Couldn't reach the computer. Try opening the panel again.",
            );
        }
    }

    pub(super) fn panel_choices(&self, menu: bool, cx: &App) -> Vec<PanelChoice> {
        let key = self.panel_key(cx);
        let files_open = self
            .chat
            .right_tabs
            .get(&key)
            .is_some_and(|tabs| tabs.contains(&RightSurface::Files));
        let pull_request = Some(
            !menu
                && self
                    .chat
                    .right_tabs
                    .get(&key)
                    .is_some_and(|tabs| tabs.contains(&RightSurface::PullRequestList)),
        );
        let review_open = self.review_surface(cx).is_some();
        // The `+` menu keeps the single-instance tools listed while open;
        // choosing one shows its existing tab.
        let mut choices = panel_choices(
            files_open && !menu,
            pull_request,
            self.space_git_detected(cx),
            review_open && !menu,
            menu,
        );
        if self.chat.front.cloud().is_some() && settings::cloud_desktop_enabled(cx) {
            choices.insert(1, PanelChoice::Desktop);
        }
        choices
    }

    fn panel_choice_shortcut(&self, choice: PanelChoice) -> Option<String> {
        (choice == PanelChoice::Terminal).then(|| {
            crate::settings::badge_combo(
                self.chrome.settings.keymap.get(ShortcutId::ToggleTerminal),
            )
        })
    }

    pub(super) fn add_panel_choice(
        &mut self,
        choice: PanelChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(choice, PanelChoice::Desktop | PanelChoice::PullRequest)
            && self.wait_for_panel_computer(choice, cx)
        {
            return;
        }
        self.chat.pending_panel_choice = None;
        match choice {
            PanelChoice::Files => self.add_files_surface(window, cx),
            PanelChoice::PullRequest => {
                let key = self.panel_key(cx);
                let tabs = self.chat.right_tabs.entry(key).or_default();
                if !tabs.contains(&RightSurface::PullRequestList) {
                    tabs.push(RightSurface::PullRequestList);
                }
                self.show_right_surface(RightSurface::PullRequestList, cx);
            }
            PanelChoice::Changes => self.open_review_tab(window, cx),
            PanelChoice::Terminal => self.add_terminal_surface(cx),
            PanelChoice::Browser => self.add_browser_surface(None, window, cx),
            PanelChoice::Desktop => self.open_desktop_panel(cx),
            PanelChoice::Simulator => self.add_simulator_surface(window, cx),
            PanelChoice::History => self.add_history_surface(window, cx),
        }
    }

    /// The empty pane: a compact, centred launcher (icon, label, shortcut).
    pub(super) fn render_surface_picker(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let rows = self
            .panel_choices(false, cx)
            .into_iter()
            .map(|choice| {
                let fade = format!("surface-card-{}", choice.id());
                let shortcut = self.panel_choice_shortcut(choice);
                let label = if self
                    .chat
                    .pending_panel_choice
                    .as_ref()
                    .is_some_and(|pending| pending.choice == choice)
                {
                    "Opening computer…"
                } else {
                    choice.label_for_conversation(self.chat.front.cloud().is_some())
                };
                div()
                    .id(SharedString::from(fade.clone()))
                    .debug_selector(move || fade.clone())
                    .role(gpui::Role::Button)
                    .aria_label(label)
                    .w_full()
                    .h(px(36.0))
                    .px(px(10.0))
                    .rounded(px(6.0))
                    .hover(|style| style.bg(theme.element_hover))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .cursor_pointer()
                    .child(
                        icon(choice.icon())
                            .size(px(16.0))
                            .flex_none()
                            .text_color(theme.text_muted),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::typography::text_sm())
                            .text_color(theme.text)
                            .child(SharedString::from(label)),
                    )
                    .children(shortcut.map(|shortcut| {
                        div()
                            .flex_none()
                            .text_size(crate::typography::text_xs())
                            .text_color(theme.text_muted.opacity(0.7))
                            .child(SharedString::from(shortcut))
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.add_panel_choice(choice, window, cx)
                    }))
            })
            .collect::<Vec<_>>();
        div()
            .size_full()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .px(px(12.0))
            .child(
                div()
                    .w_full()
                    .max_w(px(280.0))
                    .flex()
                    .flex_col()
                    .children(rows),
            )
            .into_any_element()
    }

    /// The `+` menu's card: the launcher's entries as menu rows.
    pub(super) fn render_right_plus_menu(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        if self.chat.right_plus_pr_picker.is_some() {
            return self.render_right_plus_pr_picker(theme, cx);
        }
        let theme = theme.for_popup();
        let rows = self
            .panel_choices(true, cx)
            .into_iter()
            .map(|choice| {
                let fade = format!("right-plus-{}", choice.id());
                let shortcut = self.panel_choice_shortcut(choice);
                let label = if self
                    .chat
                    .pending_panel_choice
                    .as_ref()
                    .is_some_and(|pending| pending.choice == choice)
                {
                    "Opening computer…"
                } else {
                    choice.label_for_conversation(self.chat.front.cloud().is_some())
                };
                popover::menu_row(&theme, false, fade.clone())
                    .id(SharedString::from(format!("{fade}-row")))
                    .debug_selector(move || format!("{fade}-row"))
                    .role(gpui::Role::MenuItem)
                    .aria_label(label)
                    .gap(px(10.0))
                    .font_family(theme.font_sans.clone())
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_size(crate::typography::text_sm())
                    .py(px(5.0))
                    .child(
                        icon(choice.icon())
                            .size(px(14.0))
                            .flex_none()
                            .text_color(theme.text),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(SharedString::from(label)),
                    )
                    .when(choice == PanelChoice::PullRequest, |row| {
                        row.child(
                            div().text_color(theme.text_muted).child(
                                self.linked_pr_rows(&self.right_plus_pr_row(cx), cx)
                                    .len()
                                    .to_string(),
                            ),
                        )
                        .child(
                            icon(icons::ARROW_RIGHT)
                                .size(px(12.0))
                                .text_color(theme.text_muted),
                        )
                    })
                    .children(shortcut.map(|shortcut| popover::kbd_hint(&theme, &shortcut)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if choice == PanelChoice::PullRequest {
                            this.open_right_plus_pr_picker(window, cx);
                        } else {
                            this.close_right_plus(cx);
                            this.add_panel_choice(choice, window, cx);
                        }
                    }))
            })
            .collect::<Vec<_>>();
        popover::popover_card(&theme)
            .w(px(200.0))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_right_plus(cx)))
            .child(div().flex().flex_col().children(rows))
    }
}

impl ChatSurface {
    fn right_plus_pr_row(&self, cx: &App) -> String {
        self.chat
            .front
            .cloud()
            .map(|view| RowId::cloud_key(&view.read(cx).target.workspace))
            .unwrap_or_else(|| self.chat.active_chat.clone())
    }

    fn open_right_plus_pr_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| ComposerInput::new("Search pull requests", cx));
        let subscription = cx.subscribe_in(
            &input,
            window,
            |shell, input, event: &ComposerInputEvent, window, cx| {
                if matches!(event, ComposerInputEvent::Submitted) {
                    let query = input.read(cx).text().trim().to_lowercase();
                    let rows = shell.linked_pr_rows(&shell.right_plus_pr_row(cx), cx);
                    if let Some(pr) = rows.into_iter().find(|pr| {
                        format!("{} #{} {}", pr.title, pr.number, pr.url)
                            .to_lowercase()
                            .contains(&query)
                    }) {
                        let device = shell.chat_pull_request_device(None, cx);
                        shell.close_right_plus(cx);
                        shell.open_chat_pull_request(pr.url, device, window, cx);
                    }
                }
                cx.notify();
            },
        );
        window.focus(&input.focus_handle(cx), cx);
        self.chat.right_plus_pr_picker = Some(RightPlusPrPicker {
            input,
            _subscription: subscription,
        });
        cx.notify();
    }

    fn render_right_plus_pr_picker(&mut self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let theme = theme.for_popup();
        let input = self
            .chat
            .right_plus_pr_picker
            .as_ref()
            .unwrap()
            .input
            .clone();
        let query = input.read(cx).text().trim().to_lowercase();
        let all = self.linked_pr_rows(&self.right_plus_pr_row(cx), cx);
        let empty = all.is_empty();
        let rows: Vec<_> = all
            .into_iter()
            .filter(|pr| {
                format!("{} #{} {}", pr.title, pr.number, pr.url)
                    .to_lowercase()
                    .contains(&query)
            })
            .collect();
        let device = self.chat_pull_request_device(None, cx);
        let no_matches = rows.is_empty();
        popover::popover_card(&theme)
            .w(px(260.0))
            .flex()
            .flex_col()
            .on_mouse_down_out(cx.listener(|shell, _, _, cx| shell.close_right_plus(cx)))
            .child(
                // The shared search row, with a back control in place of
                // the magnifier: the picker is one step below the `+` menu.
                div()
                    .flex_none()
                    .h(px(popover::SEARCH_ROW_HEIGHT))
                    .mx(px(-popover::CARD_INSET))
                    .mt(px(-popover::CARD_INSET))
                    .mb(px(popover::CARD_INSET))
                    .pl(px(6.0))
                    .pr(px(10.0))
                    .border_b_1()
                    .border_color(crate::theme::hairline(0.08))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .id("right-plus-pr-back")
                            .flex_none()
                            .size(px(22.0))
                            .rounded(px(6.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|el| el.bg(crate::theme::ink(0.06)))
                            // An svg paints its own text color; it does not
                            // inherit the parent's, so set it on the glyph.
                            .child(
                                icon(icons::ALT_ARROW_LEFT)
                                    .size(px(14.0))
                                    .text_color(theme.text_muted),
                            )
                            .on_click(cx.listener(|shell, _, _, cx| {
                                shell.chat.right_plus_pr_picker = None;
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1().min_w_0().child(input)),
            )
            .child(
                div()
                    .id("right-plus-pr-list")
                    .max_h(px(280.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(popover::MENU_GAP))
                    .when(no_matches, |el| {
                        el.child(
                            div()
                                .px(px(8.0))
                                .py(px(6.0))
                                .text_color(theme.text_muted)
                                .child(if empty {
                                    "No linked pull requests"
                                } else {
                                    "No matching pull requests"
                                }),
                        )
                    })
                    .children(rows.into_iter().enumerate().map(|(ix, pr)| {
                        let (glyph, color) =
                            crate::pull_request_detail::state_glyph(&pr.state, pr.draft, &theme);
                        let device = device.clone();
                        let selected = self
                            .chat
                            .right_tabs
                            .get(&self.panel_key(cx))
                            .into_iter()
                            .flatten()
                            .any(|surface| match surface {
                                RightSurface::PullRequest(id) => self
                                    .chat
                                    .chat_pull_requests
                                    .get(id)
                                    .is_some_and(|tab| tab.url == pr.url),
                                _ => false,
                            });
                        popover::picker_row(&theme, selected, false, format!("right-plus-pr-{ix}"))
                            .id(("right-plus-pr", ix))
                            .role(gpui::Role::MenuItem)
                            .child(icon(glyph).size(px(14.0)).flex_none().text_color(color))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(SharedString::from(pr.title)),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(crate::typography::text_xs())
                                    .text_color(theme.text_muted)
                                    .child(format!("#{}", pr.number)),
                            )
                            .on_click(cx.listener(move |shell, _, window, cx| {
                                shell.close_right_plus(cx);
                                shell.open_chat_pull_request(
                                    pr.url.clone(),
                                    device.clone(),
                                    window,
                                    cx,
                                );
                            }))
                    })),
            )
    }
}

/// The window's calls into its chat area (see `Shell::with_chat`).
impl Shell {
    pub(super) fn finish_pending_panel_choice(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.with_chat(cx, |chat, cx| chat.finish_pending_panel_choice(window, cx))
    }
}
