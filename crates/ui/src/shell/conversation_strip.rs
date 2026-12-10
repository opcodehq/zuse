//! The conversation tab strip. A local thread and a cloud computer each
//! supply their conversations; which have tabs, which tab shows after a
//! close, the history menu and the last selected tab are decided here once.
//! Where the two differ (a thread's strip never empties, closing a
//! computer's last tab leaves the chat), the difference is their policy.
use super::*;
use crate::localization::message as tr;
use zuse_i18n::messages as msg;

/// What closing a strip's only tab does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum LastTab {
    /// The tab stays: a thread's strip never empties.
    Stays,
    /// The chat is left: its sidebar tab closes, else the new-chat canvas
    /// shows.
    LeavesChat,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Policy {
    pub(super) last_tab: LastTab,
    /// Reopening the chat returns to its last selected tab rather than the
    /// conversation its sidebar row names.
    pub(super) remembers_selected: bool,
}

/// Who supplies a strip's conversations.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Owner {
    /// A local thread, by its root chat id: the chat registry's
    /// conversations, with the tabs the user closed kept in settings.
    Thread(String),
    /// A cloud computer, by its workspace id: the conversations it
    /// reports, with a tab for each one open in this app.
    Computer(String),
}

/// Debug and accessibility names, kept per owner so captures and scripts
/// can tell the two strips apart.
struct Names {
    strip: &'static str,
    tab: &'static str,
    /// Tabs are keyed by position rather than conversation id.
    by_index: bool,
    add: &'static str,
    add_label: &'static str,
    /// The tab's agent icon carries a small cloud.
    cloud_badge: bool,
}

impl Owner {
    pub(super) fn policy(&self) -> Policy {
        match self {
            Owner::Thread(_) => Policy {
                last_tab: LastTab::Stays,
                remembers_selected: false,
            },
            Owner::Computer(_) => Policy {
                last_tab: LastTab::LeavesChat,
                remembers_selected: true,
            },
        }
    }
    /// The id its sidebar row (and sidebar thread tab) goes by.
    fn sidebar_id(&self) -> String {
        match self {
            Owner::Thread(root) => root.clone(),
            Owner::Computer(workspace) => RowId::cloud_key(workspace),
        }
    }
    fn names(&self) -> Names {
        match self {
            Owner::Thread(_) => Names {
                strip: "thread-conversations",
                tab: "thread-conversation",
                by_index: false,
                add: "add-thread-conversation",
                add_label: "New chat in this thread",
                cloud_badge: false,
            },
            Owner::Computer(_) => Names {
                strip: "cloud-conversation-tabs",
                tab: "cloud-conversation-tab",
                by_index: true,
                add: "cloud-new-tab",
                add_label: "New chat on this computer",
                cloud_badge: true,
            },
        }
    }
}

/// A strip's tabs and history menu.
#[derive(Debug)]
pub(super) struct Strip {
    /// Conversations with a tab, in tab order.
    pub(super) open: Vec<String>,
    /// Listed conversations without a tab, most recently active first.
    pub(super) history: Vec<zuse_protocol::Chat>,
    /// The conversation in front.
    pub(super) selected: String,
    pub(super) policy: Policy,
}

/// What closing a tab does.
#[derive(Debug, PartialEq)]
pub(super) enum Closing {
    /// The id has no tab in this strip.
    NotOpen,
    /// It is the only tab: the policy decides.
    Last,
    /// The tab closes; `show` comes to the front when it was the one in front.
    Tab { show: Option<String> },
}

impl Strip {
    /// `order` lists every conversation that can hold a tab, in tab order,
    /// including one not listed yet; `listed` is what the owner reports, for
    /// the history menu. The selected conversation always has a tab, and
    /// under `LastTab::Stays` the first one keeps a tab when all were closed.
    pub(super) fn new(
        order: Vec<String>,
        is_open: impl Fn(&str) -> bool,
        listed: Vec<zuse_protocol::Chat>,
        selected: &str,
        policy: Policy,
    ) -> Self {
        let mut open: Vec<String> = order
            .iter()
            .filter(|id| *id == selected || is_open(id))
            .cloned()
            .collect();
        if open.is_empty()
            && policy.last_tab == LastTab::Stays
            && let Some(first) = order.first()
        {
            open.push(first.clone());
        }
        let mut history: Vec<_> = listed
            .into_iter()
            .filter(|chat| !open.contains(&chat.id))
            .collect();
        history
            .sort_by_key(|chat| std::cmp::Reverse(chat.last_message_at.unwrap_or(chat.created_at)));
        Self {
            open,
            history,
            selected: selected.to_owned(),
            policy,
        }
    }

    /// Closing `id`: the tab to its right comes to the front, else the one
    /// to its left.
    pub(super) fn closing(&self, id: &str) -> Closing {
        let Some(at) = self.open.iter().position(|open| open == id) else {
            return Closing::NotOpen;
        };
        if self.open.len() == 1 {
            return Closing::Last;
        }
        let show = (id == self.selected)
            .then(|| {
                self.open
                    .get(at + 1)
                    .or_else(|| at.checked_sub(1).and_then(|left| self.open.get(left)))
                    .cloned()
            })
            .flatten();
        Closing::Tab { show }
    }

    /// Whether tabs show a close button: always when closing the last tab
    /// leaves the chat, else while another tab (or another sidebar tab)
    /// would take its place.
    pub(super) fn closable(&self, sidebar_tab_closes: bool) -> bool {
        self.open.len() > 1 || self.policy.last_tab == LastTab::LeavesChat || sidebar_tab_closes
    }
}

/// The tab each chat last had in front. Cleared with the account scope.
#[derive(Default, Debug)]
pub(super) struct LastSelected(std::collections::HashMap<String, String>);

impl LastSelected {
    pub(super) fn remember(&mut self, owner: &str, id: &str) {
        self.0.insert(owner.to_owned(), id.to_owned());
    }
    /// The tab reopening `owner` returns to: the one last in front while it
    /// still has a tab, else its first tab. `None` under a policy that opens
    /// the row's own conversation.
    pub(super) fn reopen(&self, policy: Policy, owner: &str, open: &[String]) -> Option<String> {
        if !policy.remembers_selected {
            return None;
        }
        open.iter()
            .find(|id| self.0.get(owner) == Some(*id))
            .or_else(|| open.first())
            .cloned()
    }
    pub(super) fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        self.0.retain(|owner, _| keep(owner));
    }
    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// One tab as the strip draws it.
pub(super) struct StripTab {
    pub(super) id: String,
    pub(super) title: SharedString,
    pub(super) brand: Option<zuse_protocol::HarnessId>,
    /// Its agent is mid-turn.
    pub(super) working: bool,
    /// Background work its finished turn left running.
    pub(super) background: u32,
}

/// The strip of the conversation in front.
pub(super) struct FrontStrip {
    pub(super) owner: Owner,
    pub(super) strip: Strip,
}

/// "1d ago" for the history menu; a just-active conversation reads "now".
fn history_time(at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    match crate::state::format_time_ago(at, now) {
        recent if recent == "now" => recent,
        ago => format!("{ago} ago"),
    }
}

/// The agent's icon a tab leads with, the plain chat glyph before the agent
/// is known. A cloud computer's tabs carry a small cloud on its corner.
fn tab_mark(
    selector: String,
    brand: Option<zuse_protocol::HarnessId>,
    cloud: bool,
    theme: &Theme,
) -> AnyElement {
    let (path, tint) = brand.map_or((icons::CHAT_ROUND_LINE, None), |harness| {
        crate::pickers::harness_brand_icon(harness)
    });
    div()
        .relative()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .debug_selector(move || selector)
        .child(icons::brand_icon(
            path,
            14.,
            tint.unwrap_or(theme.text_muted),
        ))
        .when(cloud, |mark| {
            mark.size(px(16.)).child(
                div()
                    .absolute()
                    .right(px(-4.))
                    .bottom(px(-3.))
                    .size(px(10.))
                    .rounded_full()
                    .bg(theme.bg)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        icon(icons::DITHER_CLOUD)
                            .size(px(8.))
                            .text_color(theme.text_muted),
                    ),
            )
        })
        .into_any_element()
}

impl ChatSurface {
    /// The strip of the conversation in front: its cloud computer's, else
    /// the selected local thread's. `None` on the new-chat canvas.
    pub(super) fn front_strip(&self, cx: &App) -> Option<FrontStrip> {
        match self.chat.front.cloud() {
            Some(view) => self.computer_strip(view, cx),
            None => self.thread_strip(cx),
        }
    }

    /// A strip action may run: a cloud computer's waits while its account
    /// scope settles and the canvas composer allows navigation.
    fn strip_ready(&mut self, owner: &Owner, cx: &mut Context<Self>) -> bool {
        match owner {
            Owner::Thread(_) => true,
            Owner::Computer(_) => self.cloud_tab_navigation_ready(cx),
        }
    }

    fn show_strip_tab(&mut self, owner: &Owner, id: &str, cx: &mut Context<Self>) {
        match owner {
            Owner::Thread(_) => self.open_chat(id.to_owned(), cx),
            Owner::Computer(workspace) => self.select_computer_tab(workspace, id, cx),
        }
    }

    /// Bring the tab `id` of the strip in front forward, over any file or
    /// diff tab.
    pub(super) fn select_strip_tab(&mut self, id: &str, cx: &mut Context<Self>) {
        self.sync_cloud_tab_scope(cx);
        let Some(front) = self.front_strip(cx) else {
            return;
        };
        if !front.strip.open.iter().any(|open| open == id) {
            return;
        }
        self.activate_main_tab(None, cx);
        if id != front.strip.selected {
            self.show_strip_tab(&front.owner, id, cx);
        }
    }
}

impl Shell {
    /// Close a tab of the strip in front. Its conversation stays with its
    /// owner and the history menu lists it.
    pub(super) fn close_strip_tab(&mut self, id: &str, cx: &mut Context<Self>) {
        self.sync_cloud_tab_scope(cx);
        let Some(FrontStrip { owner, strip }) = self.front_strip(cx) else {
            return;
        };
        if !self.strip_ready(&owner, cx) {
            return;
        }
        match strip.closing(id) {
            Closing::NotOpen => return,
            Closing::Last => {
                let sidebar = owner.sidebar_id();
                let leaves = strip.policy.last_tab == LastTab::LeavesChat;
                if !leaves && !self.can_close_sidebar_thread_tab(&sidebar, cx) {
                    return;
                }
                if leaves {
                    self.forget_strip_tab(&owner, id, cx);
                }
                if !self.close_sidebar_thread_tab(&sidebar, cx) && leaves {
                    self.open_new_session(None, cx);
                }
            }
            Closing::Tab { show } => {
                self.forget_strip_tab(&owner, id, cx);
                if let Some(next) = show {
                    self.show_strip_tab(&owner, &next, cx);
                }
            }
        }
        cx.notify();
    }
}

impl ChatSurface {
    fn forget_strip_tab(&mut self, owner: &Owner, id: &str, cx: &mut Context<Self>) {
        match owner {
            Owner::Thread(root) => self.close_thread_tab(root, id, cx),
            Owner::Computer(workspace) => self.close_computer_tab(workspace, id, cx),
        }
    }

    /// Reopen a conversation from the history menu as the tab in front.
    pub(super) fn restore_strip_tab(&mut self, id: String, cx: &mut Context<Self>) {
        self.close_conversation_history(cx);
        let Some(front) = self.front_strip(cx) else {
            return;
        };
        match front.owner {
            Owner::Thread(root) => self.reopen_thread_tab(&root, id, cx),
            Owner::Computer(_) => self.reopen_computer_tab(id, cx),
        }
        self.activate_main_tab(None, cx);
    }

    /// The strip's plus: a new conversation beside the one in front, in the
    /// same thread or on the same computer.
    pub(super) fn add_strip_tab(&mut self, cx: &mut Context<Self>) {
        match self.front_strip(cx).map(|front| front.owner) {
            Some(Owner::Thread(_)) => self.add_thread_conversation(cx),
            Some(Owner::Computer(_)) => self.open_new_conversation_tab(cx),
            None => {}
        }
    }

    pub(super) fn close_conversation_history(&mut self, cx: &mut Context<Self>) {
        if self.chat.conversation_history.begin_close() {
            popover::reap_popup(cx, |shell: &mut Self| &mut shell.chat.conversation_history);
        }
    }
}

impl Shell {
    /// The strip in front: the sidebar's thread tabs, the conversation tabs,
    /// a thread's side chats, plus, the chat's file and diff tabs, and the
    /// history clock.
    pub(super) fn render_conversation_strip(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.sync_cloud_tab_scope(cx);
        if !matches!(self.route, Route::Chat) {
            return None;
        }
        let FrontStrip { owner, strip } = self.front_strip(cx)?;
        let theme = Theme::of(cx).clone();
        let tabs = match &owner {
            Owner::Thread(_) => self.thread_strip_tabs(&strip.open, cx),
            Owner::Computer(workspace) => self.computer_strip_tabs(workspace, &strip.open, cx),
        };
        let (side_chips, can_add) = match &owner {
            Owner::Thread(_) => (
                self.render_side_chat_chips(&theme, cx),
                self.state
                    .read(cx)
                    .selected_chat_row()
                    .is_some_and(|chat| !chat.archived),
            ),
            Owner::Computer(_) => (Vec::new(), true),
        };
        let main_chips = self.render_main_tab_chips(cx);
        let thread_chips = self.sidebar_thread_tab_chips(&theme, cx);
        if matches!(owner, Owner::Thread(_))
            && side_chips.is_empty()
            && main_chips.is_empty()
            && thread_chips.is_empty()
            && self.thread_strip_waits(&strip, &tabs, cx)
        {
            return None;
        }
        let names = owner.names();
        let main_tab_active = self.active_main_tab(cx).is_some();
        let closable = strip.closable(self.can_close_sidebar_thread_tab(&owner.sidebar_id(), cx));
        let chips = tabs
            .into_iter()
            .enumerate()
            .map(|(index, tab)| {
                let key = if names.by_index {
                    index.to_string()
                } else {
                    tab.id.clone()
                };
                let prefix = names.tab;
                let current = tab.id == strip.selected;
                let active = current && !main_tab_active;
                let group = SharedString::from(format!("{prefix}-{key}"));
                let mark = if tab.working {
                    div()
                        .debug_selector({
                            let key = key.clone();
                            move || format!("{prefix}-working-{key}")
                        })
                        .size(px(14.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(crate::loaders::mini_glyph_spinner(
                            format!("{prefix}-working-{key}"),
                            2.0,
                            theme.loader_glyph(),
                            cx.entity_id(),
                            cx,
                        ))
                        .into_any_element()
                } else if tab.background > 0 {
                    crate::background_work::mark(
                        format!("{prefix}-background-{key}"),
                        14.,
                        crate::background_work::TAB_LOADER,
                        tab.background,
                        &theme,
                        cx,
                    )
                } else {
                    let name = tab.brand.map_or("", crate::pickers::harness_display_name);
                    tab_mark(
                        format!("{prefix}-mark-{key}-{name}"),
                        tab.brand,
                        names.cloud_badge,
                        &theme,
                    )
                };
                let (select_id, close_id, middle_id) =
                    (tab.id.clone(), tab.id.clone(), tab.id.clone());
                tabs::conversation_tab_chip(group.clone(), tab.title.clone(), active, &theme)
                    .group(group.clone())
                    .when(closable, |d| d.pr(px(4.)))
                    .debug_selector({
                        let group = group.clone();
                        move || group.to_string()
                    })
                    .child(mark)
                    .child(div().flex_1().min_w_0().flex().child(
                        crate::surface_chrome::faded_tab_title(
                            format!("{prefix}-title-{key}"),
                            tab.title,
                        ),
                    ))
                    .when(closable, |d| {
                        d.child(
                            tabs::tab_close_button(
                                SharedString::from(format!("{prefix}-close-{key}")),
                                "Close chat",
                                false,
                                group,
                                &theme,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.close_strip_tab(&close_id, cx);
                                },
                            )),
                        )
                        .on_mouse_down(
                            MouseButton::Middle,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.close_strip_tab(&middle_id, cx);
                            }),
                        )
                    })
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.select_strip_tab(&select_id, cx)),
                    )
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        let history = self.render_conversation_history_button(&strip.history, &theme, cx);
        Some(
            div()
                .w_full()
                .flex()
                .items_center()
                .min_w_0()
                .gap(px(4.))
                .child(
                    div()
                        .id(names.strip)
                        .debug_selector(|| names.strip.into())
                        .flex()
                        .items_center()
                        .min_w_0()
                        .overflow_x_scroll()
                        .gap(px(4.))
                        .children(thread_chips)
                        .children(chips)
                        .children(side_chips)
                        .when(can_add, |d| {
                            d.child(
                                tabs::strip_button(&theme, names.add, icons::PLUS, names.add_label)
                                    .debug_selector(|| names.add.into())
                                    .on_click(cx.listener(|this, _, _, cx| this.add_strip_tab(cx))),
                            )
                        })
                        .children(main_chips),
                )
                .child(div().flex_1())
                .child(history)
                .into_any_element(),
        )
    }
}

impl ChatSurface {
    /// The strip's history clock and its menu of `closed` conversations.
    fn render_conversation_history_button(
        &self,
        closed: &[zuse_protocol::Chat],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let history_open = self.chat.conversation_history.get().is_some();
        let history = tabs::strip_button(
            theme,
            "thread-conversation-history",
            icons::HISTORY,
            "Earlier chats",
        )
        .aria_expanded(history_open)
        .when(history_open, |d| d.bg(theme.muted_fill().opacity(0.6)))
        .block_mouse_except_scroll()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, window, _| {
                window.prevent_default();
                this.chat.conversation_history.note_trigger_press();
            }),
        )
        .on_click(cx.listener(|this, _, _, cx| {
            cx.stop_propagation();
            if this.chat.conversation_history.take_press_was_open() {
                this.close_conversation_history(cx);
            } else {
                this.chat.conversation_history.open(());
                cx.notify();
            }
        }));
        if history_open {
            let closing = self.chat.conversation_history.closing_since();
            let menu = self.render_conversation_history(closed, theme, cx);
            history
                .relative()
                .child(popover::anchored_menu_below_end(
                    "thread-conversation-history-menu",
                    menu,
                    closing,
                ))
                .into_any_element()
        } else {
            history.into_any_element()
        }
    }

    /// The history menu: the strip's closed conversations, most recent
    /// first; a row reopens its conversation as the tab in front.
    fn render_conversation_history(
        &self,
        closed: &[zuse_protocol::Chat],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &theme.for_popup();
        let now = Utc::now();
        let rows = closed.iter().map(|chat| {
            let brand = chat
                .config
                .as_ref()
                .map(|c| crate::pickers::harness_brand_icon(crate::pickers::chat_provider(c)));
            let title: SharedString = chat
                .title
                .clone()
                .or_else(|| chat.last_message_preview.clone())
                .unwrap_or_else(|| "Untitled chat".into())
                .into();
            let id = chat.id.clone();
            let fade = format!("thread-history-row-{id}");
            popover::menu_row(theme, false, fade.clone())
                .id(SharedString::from(fade))
                .role(gpui::Role::MenuItem)
                .aria_label(title.clone())
                .child(icons::brand_icon(
                    brand.map_or(icons::CHAT_ROUND_LINE, |(path, _)| path),
                    14.,
                    brand.and_then(|(_, tint)| tint).unwrap_or(theme.text_muted),
                ))
                .child(div().flex_1().min_w_0().truncate().child(title))
                .child(
                    div()
                        .flex_none()
                        .text_size(crate::typography::text_xs())
                        .text_color(theme.text_muted)
                        .child(history_time(
                            chat.last_message_at.unwrap_or(chat.created_at),
                            now,
                        )),
                )
                .child(
                    icon(icons::RESTORE)
                        .size(px(13.))
                        .flex_none()
                        .text_color(theme.text_muted),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.restore_strip_tab(id.clone(), cx)))
                .into_any_element()
        });
        popover::popover_card(theme)
            .w(px(300.))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_conversation_history(cx)))
            .flex()
            .flex_col()
            .when(closed.is_empty(), |d| {
                d.child(
                    div()
                        .px(px(8.))
                        .py(px(6.))
                        .text_color(theme.text_muted)
                        .child(tr(cx, msg::native::no_earlier_chats)),
                )
            })
            .children(rows)
            .into_any_element()
    }
}

/// The window's calls into its chat area (see `Shell::with_chat`).
impl Shell {
    pub(super) fn add_strip_tab(&mut self, cx: &mut Context<Self>) {
        self.with_chat(cx, |chat, cx| chat.add_strip_tab(cx))
    }

    pub(super) fn close_conversation_history(&mut self, cx: &mut Context<Self>) {
        self.with_chat(cx, |chat, cx| chat.close_conversation_history(cx))
    }

    pub(super) fn forget_strip_tab(&mut self, owner: &Owner, id: &str, cx: &mut Context<Self>) {
        self.with_chat(cx, |chat, cx| chat.forget_strip_tab(owner, id, cx))
    }

    pub(super) fn front_strip(&self, cx: &App) -> Option<FrontStrip> {
        self.chat_surface.read(cx).front_strip(cx)
    }

    pub(super) fn render_conversation_history_button(
        &self,
        closed: &[zuse_protocol::Chat],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.with_chat(cx, |chat, cx| {
            chat.render_conversation_history_button(closed, theme, cx)
        })
    }

    pub(super) fn select_strip_tab(&mut self, id: &str, cx: &mut Context<Self>) {
        self.with_chat(cx, |chat, cx| chat.select_strip_tab(id, cx))
    }

    pub(super) fn show_strip_tab(&mut self, owner: &Owner, id: &str, cx: &mut Context<Self>) {
        self.with_chat(cx, |chat, cx| chat.show_strip_tab(owner, id, cx))
    }

    pub(super) fn strip_ready(&mut self, owner: &Owner, cx: &mut Context<Self>) -> bool {
        self.with_chat(cx, |chat, cx| chat.strip_ready(owner, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(id: &str, minutes: i64, active_minutes: Option<i64>) -> zuse_protocol::Chat {
        let base = chrono::DateTime::parse_from_rfc3339("2026-10-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        serde_json::from_value(serde_json::json!({
            "id": id, "deviceId": "local", "title": null, "archived": false,
            "createdAt": base + chrono::Duration::minutes(minutes),
            "lastMessageAt": active_minutes.map(|m| base + chrono::Duration::minutes(m)),
            "threadId": "root",
        }))
        .unwrap()
    }

    fn ids(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| id.to_string()).collect()
    }

    fn history(strip: &Strip) -> Vec<&str> {
        strip.history.iter().map(|chat| chat.id.as_str()).collect()
    }

    /// The two adapters as the shell feeds them. A thread lists every
    /// conversation in the registry and keeps the closed ones; a computer
    /// keeps the open ones, in the order their tabs opened.
    enum Fake {
        Thread { closed: Vec<String> },
        Computer { open: Vec<String> },
    }

    impl Fake {
        fn owner(&self) -> Owner {
            match self {
                Fake::Thread { .. } => Owner::Thread("root".into()),
                Fake::Computer { .. } => Owner::Computer("task".into()),
            }
        }
        fn strip(&self, listed: &[zuse_protocol::Chat], selected: &str) -> Strip {
            let policy = self.owner().policy();
            match self {
                Fake::Thread { closed } => Strip::new(
                    listed.iter().map(|chat| chat.id.clone()).collect(),
                    |id| !closed.iter().any(|closed| closed == id),
                    listed.to_vec(),
                    selected,
                    policy,
                ),
                Fake::Computer { open } => {
                    Strip::new(open.clone(), |_| true, listed.to_vec(), selected, policy)
                }
            }
        }
        fn close(&mut self, id: &str) {
            match self {
                Fake::Thread { closed } => closed.push(id.into()),
                Fake::Computer { open } => open.retain(|open| open != id),
            }
        }
        fn reopen(&mut self, id: &str) {
            match self {
                Fake::Thread { closed } => closed.retain(|closed| closed != id),
                Fake::Computer { open } => open.push(id.into()),
            }
        }
    }

    fn adapters() -> [Fake; 2] {
        [
            Fake::Thread { closed: Vec::new() },
            Fake::Computer {
                open: ids(&["root", "b", "c"]),
            },
        ]
    }

    fn conversations() -> Vec<zuse_protocol::Chat> {
        vec![
            chat("root", 0, None),
            chat("b", 2, Some(5)),
            chat("c", 3, Some(90)),
        ]
    }

    /// Closing the tab in front shows its right neighbour, then its left;
    /// the closed ones reopen from history, most recently active first.
    #[test]
    fn closing_shows_a_neighbour_and_history_reopens_it() {
        let listed = conversations();
        for mut adapter in adapters() {
            let strip = adapter.strip(&listed, "b");
            assert_eq!(strip.open, ids(&["root", "b", "c"]));
            assert_eq!(
                strip.closing("b"),
                Closing::Tab {
                    show: Some("c".into())
                }
            );
            assert_eq!(strip.closing("root"), Closing::Tab { show: None });
            assert_eq!(strip.closing("gone"), Closing::NotOpen);
            adapter.close("b");
            let strip = adapter.strip(&listed, "c");
            assert_eq!(
                strip.closing("c"),
                Closing::Tab {
                    show: Some("root".into())
                }
            );
            adapter.close("c");
            let strip = adapter.strip(&listed, "root");
            assert_eq!(strip.open, ids(&["root"]));
            assert_eq!(history(&strip), ["c", "b"]);
            adapter.reopen("b");
            let strip = adapter.strip(&listed, "b");
            assert!(strip.open.contains(&"b".to_owned()));
            assert_eq!(history(&strip), ["c"]);
        }
    }

    /// The last tab follows its owner's policy: a thread's strip never
    /// empties, a computer's last close leaves the chat (#339).
    #[test]
    fn the_last_tab_follows_the_owners_policy() {
        let listed = vec![chat("root", 0, None)];
        for adapter in [
            Fake::Thread { closed: Vec::new() },
            Fake::Computer {
                open: ids(&["root"]),
            },
        ] {
            let strip = adapter.strip(&listed, "root");
            assert_eq!(strip.closing("root"), Closing::Last);
            match adapter {
                Fake::Thread { .. } => {
                    assert_eq!(strip.policy.last_tab, LastTab::Stays);
                    assert!(!strip.closable(false), "the only tab has no ×");
                    assert!(strip.closable(true), "unless a sidebar tab takes over");
                }
                Fake::Computer { .. } => {
                    assert_eq!(strip.policy.last_tab, LastTab::LeavesChat);
                    assert!(strip.closable(false));
                }
            }
        }
        // Everything closed in a thread (closed from another window, say):
        // the first conversation keeps its tab.
        let thread = Fake::Thread {
            closed: ids(&["root", "b"]),
        };
        let listed = vec![chat("root", 0, None), chat("b", 1, None)];
        let strip = thread.strip(&listed, "elsewhere");
        assert_eq!(
            (strip.open.clone(), history(&strip)),
            (ids(&["root"]), vec!["b"])
        );
        let strip = thread.strip(&listed, "b");
        assert_eq!(strip.open, ids(&["b"]), "the selected one always shows");
    }

    /// Reopening a chat returns to the tab it last had in front while that
    /// tab is open, else its first one (#488); a thread's row opens its own
    /// conversation.
    #[test]
    fn reopening_returns_to_the_last_selected_tab_under_its_policy() {
        for adapter in adapters() {
            let owner = adapter.owner();
            let policy = owner.policy();
            let mut last = LastSelected::default();
            last.remember("task", "c");
            let open = ids(&["root", "b", "c"]);
            match owner {
                Owner::Thread(_) => assert_eq!(last.reopen(policy, "task", &open), None),
                Owner::Computer(_) => {
                    assert_eq!(last.reopen(policy, "task", &open).as_deref(), Some("c"));
                    // Closed since: the first tab.
                    assert_eq!(
                        last.reopen(policy, "task", &open[..2]).as_deref(),
                        Some("root")
                    );
                    assert_eq!(last.reopen(policy, "other", &[]), None);
                    last.retain(|owner| owner != "task");
                    assert!(last.is_empty());
                }
            }
        }
    }

    /// A conversation just opened (plus, before the owner lists it) has a
    /// tab and never shows in history (#372).
    #[test]
    fn a_pending_conversation_not_yet_listed_keeps_its_tab() {
        let listed = vec![chat("root", 0, None)];
        let computer = Fake::Computer {
            open: ids(&["root", "pending"]),
        };
        let strip = computer.strip(&listed, "pending");
        assert_eq!(strip.open, ids(&["root", "pending"]));
        assert!(strip.history.is_empty());
        // A thread lists its pending conversation in the registry at once,
        // ahead of the engine's own list.
        let thread = Fake::Thread { closed: Vec::new() };
        let mut listed = listed;
        listed.push(chat("pending", 1, None));
        let strip = thread.strip(&listed, "pending");
        assert_eq!(strip.open, ids(&["root", "pending"]));
        assert!(strip.history.is_empty());
    }
}
