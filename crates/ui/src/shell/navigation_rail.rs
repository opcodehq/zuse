//! The icon rail at the window's left edge. It holds the app's sections, so
//! the list beside it shows one thing at a time: threads, or Interns. The
//! pages without a list (Automations, Pull requests, Plugins) take the list's
//! room. The rail stays while the list is hidden; only Settings, which takes
//! over the whole window, replaces it.
use super::*;
use crate::localization::message as tr;
use zuse_i18n::messages as msg;

/// The rail's width. The rest of the window lays out beside it, so widths and
/// positions measured from the window's left edge subtract this.
pub(crate) const RAIL_WIDTH: f32 = 56.0;

/// Active rail width for the current experimental setting.
pub(crate) fn rail_width_for(cx: &App) -> f32 {
    if crate::settings::navigation_rail_enabled(cx) {
        RAIL_WIDTH
    } else {
        0.0
    }
}

/// Horizontal inset occupied beside full-width pages (Automations, Plugins, Skills):
/// the icon rail when enabled (which hides the list), or the classic sidebar width
/// while expanded.
pub(crate) fn page_sidebar_inset(cx: &App) -> f32 {
    let prefs = crate::settings::current(cx);
    if prefs.experimental_navigation_rail {
        RAIL_WIDTH
    } else if prefs.sidebar_collapsed {
        0.0
    } else {
        prefs.sidebar_width
    }
}
/// One icon button's side, shared with the account controls at the foot.
const BUTTON: f32 = zuse_viewport::sidebar_controls::STACKED_SIZE;

/// What the list column shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ListSection {
    Threads,
    Interns,
}

/// A thread the rail can return to.
#[derive(Debug, Clone, PartialEq)]
enum LastThread {
    Chat(NavEntry),
    Cloud { workspace: String },
}

/// The conversation last in front in each section.
#[derive(Default)]
pub(super) struct LastConversations {
    thread: Option<LastThread>,
    /// The computer's key and the chat on it.
    intern: Option<(String, String)>,
    /// The Interns icon was clicked while the Intern lists were still
    /// loading: the list shows (with nothing in front changed) until what
    /// was in front changes, and the first Intern to arrive opens.
    awaiting_intern: Option<FrontMark>,
}

/// What is in front: the page, and the conversation on it.
type FrontMark = (Route, Option<crate::computers::ChatRef>, Option<String>);

/// Where a click on the Interns icon goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum InternsTab {
    /// An Intern's chat: the computer's key and the chat on it.
    Open(String, String),
    /// The list alone: Interns may exist that have not loaded yet.
    List,
    /// The New Intern page: every list is in and none has an Intern.
    New,
}

/// The one decision behind the Interns icon. `listed` is every listed
/// Intern with its computer's key, in list order; `settled` says every list
/// is complete. The last opened Intern wins if still listed, else the first;
/// with none listed, New Intern only once the lists are settled, never
/// while one is loading or a cloud or team Intern is known but not read
/// yet (ZAP-40).
pub(super) fn interns_tab_target(
    last: Option<&(String, String)>,
    listed: &[(String, &zuse_protocol::interns::Intern)],
    settled: bool,
) -> InternsTab {
    let is_last = |intern: &zuse_protocol::interns::Intern| {
        last.is_some_and(|(_, last)| {
            intern.coordinator_chat_id == *last
                || intern.previous_coordinator_chats.contains(last)
                || intern.workers.iter().any(|worker| worker.chat_id == *last)
        })
    };
    if let Some((computer, chat)) = last.filter(|_| listed.iter().any(|(_, z)| is_last(z))) {
        return InternsTab::Open(computer.clone(), chat.clone());
    }
    match listed.first() {
        Some((computer, intern)) => {
            InternsTab::Open(computer.clone(), intern.coordinator_chat_id.clone())
        }
        None if settled => InternsTab::New,
        None => InternsTab::List,
    }
}

impl Route {
    /// Whether the page leaves room for the list column.
    pub(super) fn shows_list(self) -> bool {
        !matches!(
            self,
            Route::Automations | Route::PullRequests | Route::Plugins
        )
    }
}

pub(super) struct RailPane {
    pub(super) shell: gpui::WeakEntity<Shell>,
    pub(super) _observation: Subscription,
}

impl Render for RailPane {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(shell) = self.shell.upgrade() else {
            return div().into_any_element();
        };
        shell.update(cx, |shell, cx| {
            let theme = Theme::of(cx).clone();
            shell.render_rail_items(&theme, cx)
        })
    }
}

impl Shell {
    /// Whether the experimental icon rail is active.
    pub(super) fn rail_enabled(&self) -> bool {
        self.settings.experimental_navigation_rail
    }

    /// Width reserved for the icon rail (0 while off).
    pub(super) fn rail_width(&self) -> f32 {
        if self.rail_enabled() { RAIL_WIDTH } else { 0.0 }
    }

    /// Whether the list column is put away, by hand or by the page shown.
    pub(super) fn list_hidden(&self) -> bool {
        self.settings.sidebar_collapsed || (self.rail_enabled() && !self.route.shows_list())
    }

    /// The section the front conversation belongs to, regardless of rail visibility.
    fn front_section(&self, cx: &App) -> ListSection {
        let intern = matches!(self.route, Route::Intern)
            || match self.chat(cx).front.cloud() {
                Some(view) => {
                    let chat = &view.read(cx).target.initial_session;
                    self.state.read(cx).is_intern_chat(chat)
                }
                None => self.front_chat(cx).is_some_and(|front| {
                    self.front_source(cx).read(cx).is_intern_chat(&front.chat)
                }),
            };
        if intern {
            ListSection::Interns
        } else {
            ListSection::Threads
        }
    }

    /// The list follows the conversation in front, however it was opened.
    pub(super) fn list_section(&self, cx: &App) -> ListSection {
        if !self.rail_enabled() || !self.state.read(cx).interns_enabled(cx) {
            return ListSection::Threads;
        }
        if self.awaiting_intern(cx) {
            return ListSection::Interns;
        }
        self.front_section(cx)
    }

    fn front_mark(&self, cx: &App) -> FrontMark {
        let cloud = self
            .chat(cx)
            .front
            .cloud()
            .map(|view| view.read(cx).target.initial_session.clone());
        (self.route, self.front_chat(cx), cloud)
    }

    /// Whether the Interns list shows for a click still waiting on its lists.
    pub(super) fn awaiting_intern(&self, cx: &App) -> bool {
        self.last_conversations
            .awaiting_intern
            .as_ref()
            .is_some_and(|mark| *mark == self.front_mark(cx))
    }

    /// Every listed Intern's computer key and coordinator chat, and whether
    /// every computer's Intern list is complete.
    pub(super) fn interns_tab_lists(
        &self,
        cx: &App,
    ) -> (Vec<(String, zuse_protocol::interns::Intern)>, bool) {
        let mut listed = Vec::new();
        let mut settled = true;
        for on in self.row_computers(cx) {
            let state = on.source.client(cx);
            let state = state.read(cx);
            settled &= state.intern_list_settled();
            for intern in self.listed_interns(state, cx) {
                listed.push((on.key.clone(), intern.clone()));
            }
        }
        (listed, settled)
    }

    /// After a state change: if the Interns icon waits on its lists, check
    /// them once this update is done.
    pub(super) fn recheck_awaited_intern(&mut self, cx: &mut Context<Self>) {
        if self.last_conversations.awaiting_intern.is_none() {
            return;
        }
        let this = cx.entity().downgrade();
        cx.defer(move |cx| {
            let _ = this.update(cx, |shell, cx| shell.open_awaited_intern(cx));
        });
    }

    /// Once the Interns icon's list arrives, open the Intern it would have.
    pub(super) fn open_awaited_intern(&mut self, cx: &mut Context<Self>) {
        if !self.awaiting_intern(cx) {
            self.last_conversations.awaiting_intern = None;
            return;
        }
        let (listed, settled) = self.interns_tab_lists(cx);
        if listed.is_empty() && !settled {
            return;
        }
        // Settled with none: the list stays, its New Intern button there.
        self.last_conversations.awaiting_intern = None;
        if let InternsTab::Open(computer, chat) = interns_tab_target(
            self.last_conversations.intern.as_ref(),
            &listed
                .iter()
                .map(|(k, z)| (k.clone(), z))
                .collect::<Vec<_>>(),
            settled,
        ) {
            self.open_intern_chat_on(&computer, chat, cx);
        } else {
            cx.notify();
        }
    }

    /// Note the conversation in front, so its section's icon returns to it.
    pub(super) fn note_front_conversation(&mut self, cx: &App) {
        if !matches!(self.route, Route::Chat) {
            return;
        }
        let cloud = self.chat(cx).front.cloud().map(|view| {
            let target = &view.read(cx).target;
            (target.workspace.clone(), target.initial_session.clone())
        });
        let front = self.front_chat(cx);
        match self.front_section(cx) {
            ListSection::Interns => {
                self.last_conversations.intern = match cloud {
                    Some((_, chat)) => Some((crate::computers::LOCAL.to_owned(), chat)),
                    None => front.map(|front| (front.computer, front.chat)),
                }
            }
            ListSection::Threads => {
                self.last_conversations.thread = Some(match (cloud, front) {
                    (Some((workspace, _)), _) => LastThread::Cloud { workspace },
                    (None, Some(front)) if front.computer != crate::computers::LOCAL => {
                        LastThread::Chat(NavEntry::ComputerChat(front))
                    }
                    (None, front) => LastThread::Chat(NavEntry::Chat(
                        front.map(|front| front.chat).unwrap_or_default(),
                    )),
                })
            }
        }
    }

    /// Show the conversation already in front again, from another page. With
    /// it already shown, the click brings a hidden list back.
    fn return_to_front(&mut self, cx: &mut Context<Self>) {
        if matches!(self.route, Route::Chat) {
            if self.settings.sidebar_collapsed {
                self.toggle_sidebar(cx);
            }
            return;
        }
        self.set_route(Route::Chat, cx);
        if self.chat(cx).front.cloud().is_none() {
            let entry = match self.front_chat(cx) {
                Some(front) if front.computer != crate::computers::LOCAL => {
                    NavEntry::ComputerChat(front)
                }
                front => NavEntry::Chat(front.map(|front| front.chat).unwrap_or_default()),
            };
            self.nav.push(entry);
        }
        self.focus_composer(cx);
        cx.notify();
    }

    pub(super) fn open_threads(&mut self, cx: &mut Context<Self>) {
        self.set_voice_stage_open(false, cx);
        self.close_chat_menu(cx);
        if self.list_section(cx) == ListSection::Threads {
            self.return_to_front(cx);
            return;
        }
        let last = self.last_conversations.thread.clone();
        let canvas = NavEntry::Chat(String::new());
        let entry = match last {
            Some(LastThread::Cloud { workspace })
                if self.cloud_sidebar_row(&workspace, cx).is_some() =>
            {
                self.open_cloud_workspace(&workspace, cx);
                return;
            }
            Some(LastThread::Chat(entry)) if self.thread_still_open(&entry, cx) => entry,
            _ => canvas,
        };
        self.nav.push(entry.clone());
        self.apply_nav(entry, cx);
    }

    /// Whether a thread can still be returned to: not archived or deleted.
    fn thread_still_open(&self, entry: &NavEntry, cx: &App) -> bool {
        let listed = |state: &AppState, id: &str| {
            state
                .chats
                .iter()
                .any(|chat| chat.id == id && !chat.archived)
        };
        match entry {
            NavEntry::Chat(id) => id.is_empty() || listed(self.state.read(cx), id),
            NavEntry::ComputerChat(chat) => self
                .computers
                .client_of(&chat.computer)
                .is_some_and(|state| listed(state.read(cx), &chat.chat)),
            _ => false,
        }
    }

    pub(crate) fn open_interns(&mut self, cx: &mut Context<Self>) {
        self.set_voice_stage_open(false, cx);
        self.close_chat_menu(cx);
        if self.list_section(cx) == ListSection::Interns {
            // New Intern is a page of its own; a click on it only shows the list.
            if matches!(self.route, Route::Intern) {
                if self.settings.sidebar_collapsed {
                    self.toggle_sidebar(cx);
                }
            } else {
                self.return_to_front(cx);
            }
            return;
        }
        let (listed, settled) = self.interns_tab_lists(cx);
        let listed: Vec<_> = listed.iter().map(|(k, z)| (k.clone(), z)).collect();
        match interns_tab_target(self.last_conversations.intern.as_ref(), &listed, settled) {
            InternsTab::Open(computer, chat) => {
                self.last_conversations.awaiting_intern = None;
                self.open_intern_chat_on(&computer, chat, cx)
            }
            // Interns may still arrive: show their list, never New Intern.
            InternsTab::List => {
                if !self.route.shows_list() {
                    self.return_to_front(cx);
                } else if self.settings.sidebar_collapsed {
                    self.toggle_sidebar(cx);
                }
                self.last_conversations.awaiting_intern = Some(self.front_mark(cx));
                cx.notify();
            }
            InternsTab::New => self.pick_new_intern_computer(cx),
        }
    }

    /// Threads whose agent asked something and waits for an answer.
    fn waiting_threads(&self, cx: &App) -> usize {
        use zuse_protocol::ChatIndicator::AwaitingInput;
        let now = Utc::now();
        let chats: usize = self
            .row_computers(cx)
            .iter()
            .map(|on| {
                self.computer_sidebar_chats(on, on.source.read(cx), now, None, cx)
                    .into_iter()
                    .filter(|(status, _)| *status == AwaitingInput)
                    .count()
            })
            .sum();
        let clouds = self
            .cloud_sidebar_groups(cx)
            .iter()
            .flat_map(|group| &group.rows)
            .filter(|row| self.cloud_row_status(row, cx) == AwaitingInput)
            .count();
        chats + clouds
    }

    /// Decisions and issues the listed Interns left for the user.
    fn waiting_intern_items(&self, cx: &App) -> usize {
        self.row_computers(cx)
            .iter()
            .map(|on| {
                let state = on.source.client(cx);
                self.listed_interns(state.read(cx), cx)
                    .map(super::interns::waiting_items)
                    .sum::<usize>()
            })
            .sum()
    }

    /// The rail as the window places it.
    pub(super) fn render_rail(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let drag = self.titlebar_drag_region(
            "rail-titlebar",
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(px(Theme::TITLEBAR_HEIGHT)),
            cx,
        );
        div()
            .id("navigation-rail")
            .debug_selector(|| "navigation-rail".into())
            .role(gpui::Role::Navigation)
            .aria_label("Sections")
            .relative()
            .flex_none()
            .w(px(RAIL_WIDTH))
            .h_full()
            .child(drag)
            .child(
                self.rail_pane
                    .clone()
                    .cached(gpui::StyleRefinement::default().w(px(RAIL_WIDTH)).h_full()),
            )
            .into_any_element()
    }

    fn render_rail_items(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let interns =
            self.state.read(cx).interns_enabled(cx) && !self.intern_computer_choices(cx).is_empty();
        let section = self.route.shows_list().then(|| self.list_section(cx));
        let threads_active = section == Some(ListSection::Threads);
        let interns_active = section == Some(ListSection::Interns);
        let waiting_threads = self.waiting_threads(cx);
        let waiting_interns = if interns {
            self.waiting_intern_items(cx)
        } else {
            0
        };
        self.update_sidebar_controls(cx);
        let update = self.render_update_pill(theme, cx);
        let awake = self.render_keep_awake_mark(theme, cx);
        let help = self.render_help_trigger(theme, cx);
        let settings = self.render_settings_trigger(theme, cx);
        let pull_requests = tr(cx, msg::native::pull_requests);
        let cloud = zuse_viewport::cloud_gate::enabled();
        let corner_taken = (cfg!(target_os = "macos") && !self.fullscreen.unwrap_or(false))
            || self.linux_left_caption_count() > 0;
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            // The logo takes the corner unless window buttons do; then it
            // sits below them.
            .pt(px(if corner_taken {
                Theme::TITLEBAR_HEIGHT + 2.0
            } else {
                12.0
            }))
            .pb(px(10.0))
            .gap(px(4.0))
            .child(
                div()
                    .debug_selector(|| "workspace-app-logo".into())
                    .size(px(22.0))
                    .mb(px(10.0))
                    .flex_none()
                    .child(icon(icons::ZUSE_LOGO).size_full().text_color(theme.text)),
            )
            .child(
                rail_button(
                    "rail-threads",
                    icons::CHAT_ROUND_LINE,
                    "Threads",
                    threads_active,
                    waiting_threads,
                    theme,
                )
                .on_click(cx.listener(|this, _, _, cx| this.open_threads(cx))),
            )
            .when(interns, |rail| {
                rail.child(
                    rail_button(
                        "rail-interns",
                        icons::BOT,
                        "Interns",
                        interns_active,
                        waiting_interns,
                        theme,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.open_interns(cx))),
                )
            })
            .child(
                rail_button(
                    "rail-automations",
                    icons::FAST_TIER,
                    "Automations",
                    matches!(self.route, Route::Automations),
                    0,
                    theme,
                )
                .on_click(cx.listener(|this, _, _, cx| this.open_automations_page(None, cx))),
            )
            // Pull requests span every chat, so they sit with the sections
            // rather than in a chat's top bar.
            .child(
                rail_button(
                    "rail-pull-requests",
                    icons::PULL_REQUEST,
                    pull_requests,
                    matches!(self.route, Route::PullRequests),
                    0,
                    theme,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.settings_focus_pending = false;
                    this.open_pull_requests(cx);
                })),
            )
            // Plugins need the Zuse account, which local-only builds hide.
            .child(if cloud {
                rail_button(
                    "rail-plugins",
                    icons::SETTINGS_PLUGINS,
                    "Plugins",
                    matches!(self.route, Route::Plugins),
                    0,
                    theme,
                )
                .on_click(cx.listener(|this, _, _, cx| this.open_plugins_page(cx)))
            } else {
                rail_button(
                    "rail-skills",
                    icons::SKILL,
                    "Skills",
                    matches!(self.route, Route::Plugins),
                    0,
                    theme,
                )
                .on_click(cx.listener(|this, _, _, cx| this.open_skills_page(cx)))
            })
            .child(div().flex_1())
            .children(update)
            .children(awake)
            .child(help)
            .child(
                div()
                    .relative()
                    .child(settings)
                    .child(crate::tour::anchor(crate::tour::Anchor::Settings)),
            )
            .child(
                div()
                    .relative()
                    .child(self.sidebar_controls.clone())
                    .child(crate::tour::anchor(crate::tour::Anchor::Workspace)),
            )
            .into_any_element()
    }

    /// The list column on Interns: every computer's Interns and nothing else.
    pub(super) fn render_interns_column(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut rows: Vec<AnyElement> = self.render_lead_row(theme, cx).into_iter().collect();
        for on in self.row_computers(cx) {
            rows.push(self.render_intern_sidebar_rows(&on, theme, cx));
        }
        // Clicked before a workspace's first list ever arrived: say so
        // rather than look empty. One seen before shows what it had.
        if self.awaiting_intern(cx) && !self.state.read(cx).interns_seen() {
            rows.push(
                div()
                    .debug_selector(|| "interns-loading".into())
                    .px(px(16.0))
                    .py(px(6.0))
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child("Loading Interns…")
                    .into_any_element(),
            );
        }
        let list = div()
            .id("interns-list")
            .debug_selector(|| "interns-list".into())
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .pt(px(SIDEBAR_LIST_PAD_TOP))
            .flex()
            .flex_col()
            .children(rows);
        div()
            .w(px((self.sidebar_content_width(cx)
                - self.workspace_gutter())
            .max(0.)))
            .h_full()
            .flex()
            .flex_col()
            .children(self.render_cloud_sidebar_status(theme, cx))
            .child(list)
            .children(self.render_connection_pill(theme, cx))
            .into_any_element()
    }
}

/// One section's icon. The number says how many things there wait for the
/// user; the open section's own list shows them instead.
fn rail_button(
    id: &'static str,
    glyph: &'static str,
    label: impl Into<SharedString>,
    active: bool,
    waiting: usize,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let label: SharedString = label.into();
    let spoken: SharedString = if waiting > 0 {
        format!("{label}, {waiting} waiting for you").into()
    } else {
        label.clone()
    };
    let hover_text = theme.text;
    div()
        .id(id)
        .debug_selector(move || id.into())
        .group("rail-button")
        .role(gpui::Role::Button)
        .aria_label(spoken)
        .aria_selected(active)
        .tab_index(0)
        .relative()
        .size(px(BUTTON))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(9.0))
        .cursor_pointer()
        .when(active, |el| el.bg(crate::theme::glass_selected_bg()))
        .when(!active, |el| el.hover(|el| el.bg(theme.glass_hover())))
        .focus_visible(|el| el.border_1().border_color(theme.border_strong))
        .tip_beside(label)
        .child(
            icon(glyph)
                .size(px(18.0))
                .text_color(if active {
                    theme.text_strong
                } else {
                    theme.text_muted
                })
                .when(!active, |el| {
                    el.group_hover("rail-button", move |el| el.text_color(hover_text))
                }),
        )
        .when(waiting > 0 && !active, |el| {
            el.child(
                div()
                    .debug_selector(move || format!("{id}-waiting"))
                    .absolute()
                    .top(px(3.0))
                    .right(px(2.0))
                    .min_w(px(14.0))
                    .h(px(14.0))
                    .px(px(3.0))
                    .rounded_full()
                    .bg(theme.warning)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(9.5))
                    .line_height(px(14.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(gpui::black())
                    .child(if waiting > 99 {
                        "99+".to_owned()
                    } else {
                        waiting.to_string()
                    }),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::{InternsTab, interns_tab_target};

    fn intern(id: &str) -> zuse_protocol::interns::Intern {
        let mut intern = zuse_protocol::interns::launch_placeholder(&serde_json::json!({
            "internId": id, "commandId": format!("intern-launch-{id}"),
            "action": {"type": "create", "config": {"name": id, "purpose": "",
                "homeDeviceId": "d", "workerDeviceId": "d", "repositories": [],
                "coordinatorModel": {"harness": "mock", "model": "mock"},
                "maxConcurrentWorkers": 4, "maxFollowups": 3}}
        }))
        .unwrap();
        intern.coordinator_chat_id = format!("intern-{id}");
        intern
    }

    /// The Interns icon opens the last opened Intern, else the first; New
    /// Intern only when every list is in and empty. A list still loading,
    /// or a cloud or team Intern not read yet, shows the list. (ZAP-40)
    #[test]
    fn the_interns_icon_opens_new_intern_only_for_a_loaded_empty_list() {
        let (a, b) = (intern("a"), intern("b"));
        let listed = vec![("local".to_owned(), &a), ("cloud:w".to_owned(), &b)];
        let open = |key: &str, chat: &str| InternsTab::Open(key.into(), chat.into());
        for settled in [true, false] {
            assert_eq!(
                interns_tab_target(None, &listed, settled),
                open("local", "intern-a")
            );
            let last = ("cloud:w".to_owned(), "intern-b".to_owned());
            assert_eq!(
                interns_tab_target(Some(&last), &listed, settled),
                open("cloud:w", "intern-b")
            );
            // One no longer listed: the first instead.
            let gone = ("local".to_owned(), "intern-gone".to_owned());
            assert_eq!(
                interns_tab_target(Some(&gone), &listed, settled),
                open("local", "intern-a")
            );
        }
        let last = ("local".to_owned(), "intern-a".to_owned());
        assert_eq!(
            interns_tab_target(Some(&last), &[], false),
            InternsTab::List
        );
        assert_eq!(interns_tab_target(None, &[], false), InternsTab::List);
        assert_eq!(interns_tab_target(Some(&last), &[], true), InternsTab::New);
        assert_eq!(interns_tab_target(None, &[], true), InternsTab::New);
    }
}
