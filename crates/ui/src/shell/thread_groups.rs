//! Activity sidebar thread groups: user-named groups that keep related threads
//! together across projects and computers (synced via `SidebarPreferences`,
//! with device-local collapse state).
use super::*;
use gpui::{ClickEvent, FontWeight, Hsla, Size};
use zuse_protocol::activity::ActivityShelf;
use zuse_protocol::{
    AttentionRequest, ChatIndicator, SidebarPinChange, THREAD_GROUP_COLORS, ThreadGroup,
    ThreadGroupChange, collapsed_group_indicator, normalize_thread_group_name,
    thread_group_collapsed, toggle_thread_group_collapse,
};

pub(super) const THREAD_GROUP_HEADER_HEIGHT: f32 = 30.0;

/// Curated icons shared by Desktop and Web thread-group editors.
pub(super) const THREAD_GROUP_ICONS: &[(&str, &str)] = &[
    ("folder-tree", icons::FOLDER_TREE),
    ("folder", icons::FOLDER),
    ("bookmark", icons::BOOKMARK),
    ("flag", icons::FLAG),
    ("tag", icons::TAG),
    ("star", icons::STAR),
    ("globe", icons::GLOBE),
    ("cloud", icons::CLOUD),
    ("terminal", icons::TERMINAL),
    ("file-code", icons::FILE_CODE),
    ("magic-stick-3", icons::MAGIC_STICK_3),
    ("action-build", icons::ACTION_BUILD),
    ("action-debug", icons::ACTION_DEBUG),
    ("checklist", icons::CHECKLIST),
    ("widget", icons::WIDGET),
    ("bot", icons::BOT),
];

pub(super) fn thread_group_icon_path(name: Option<&str>) -> Option<&'static str> {
    let key = name?;
    THREAD_GROUP_ICONS
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, path)| *path)
}

pub(super) fn thread_group_accent(color: Option<&str>) -> Option<Hsla> {
    let hex = match color? {
        "blue" => 0x3b82f6u32,
        "purple" => 0x8b5cf6,
        "pink" => 0xec4899,
        "red" => 0xef4444,
        "orange" => 0xf97316,
        "amber" => 0xf59e0b,
        "green" => 0x22c55e,
        "teal" => 0x14b8a6,
        "cyan" => 0x06b6d4,
        "gray" => 0x94a3b8,
        _ => return None,
    };
    Some(gpui::rgb(hex).into())
}

#[derive(Clone)]
pub(super) struct SidebarGroupDrag {
    pub computer: String,
    pub profile_key: String,
    pub shelf: ActivityShelf,
    pub group_id: String,
    pub label: SharedString,
}

pub(super) enum ThreadGroupDialogMode {
    Add {
        session_id: String,
        current_group_id: Option<String>,
    },
    Edit {
        group_id: String,
        icon: Option<String>,
        color: Option<String>,
    },
}

pub(super) struct ThreadGroupDialog {
    pub computer: String,
    pub profile: String,
    pub mode: ThreadGroupDialogMode,
    pub input: Entity<ComposerInput>,
    pub focus_pending: bool,
    pub _events: Subscription,
}

impl Shell {
    pub(super) fn active_thread_groups(&self, on: &RowComputer, cx: &App) -> Vec<ThreadGroup> {
        let local = on.source.read(cx).workspace_scope == Some(WorkspaceScope::Local);
        let mut groups = if local {
            self.active_sidebar_pin_profile_key(on, cx)
                .and_then(|key| {
                    self.settings
                        .sidebar_thread_groups_by_profile
                        .get(&key)
                        .cloned()
                })
                .unwrap_or_default()
        } else {
            on.source.read(cx).sidebar_preferences.thread_groups.clone()
        };
        if !local
            && self.optimistic_sidebar_pins(on, cx).is_some()
            && let Some(pending) = self
                .rows_ref(&on.key)
                .and_then(|rows| rows.pin_write.as_ref())
        {
            for change in &pending.queue {
                change.project_thread_groups(&mut groups);
            }
        }
        groups
    }

    pub(super) fn thread_group_for_session(
        &self,
        on: &RowComputer,
        session_id: &str,
        cx: &App,
    ) -> Option<ThreadGroup> {
        self.active_thread_groups(on, cx)
            .into_iter()
            .find(|g| g.session_ids.iter().any(|id| id == session_id))
    }

    pub(super) fn thread_group_collapsed(&self, shelf: ActivityShelf, group_id: &str) -> bool {
        thread_group_collapsed(
            shelf,
            group_id,
            &self.settings.sidebar_toggled_thread_groups,
        )
    }

    pub(super) fn toggle_thread_group(
        &mut self,
        shelf: ActivityShelf,
        group_id: &str,
        cx: &mut Context<Self>,
    ) {
        toggle_thread_group_collapse(
            &mut self.settings.sidebar_toggled_thread_groups,
            shelf,
            group_id,
        );
        self.schedule_save(cx);
        cx.notify();
    }

    pub(super) fn change_thread_group(
        &mut self,
        on: &RowComputer,
        change: ThreadGroupChange,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(key) = self.active_sidebar_pin_profile_key(on, cx) else {
            return false;
        };
        if on.source.read(cx).workspace_scope == Some(WorkspaceScope::Local) {
            change.project(
                self.settings
                    .sidebar_thread_groups_by_profile
                    .entry(key)
                    .or_default(),
            );
            self.schedule_save(cx);
            cx.notify();
            true
        } else {
            if !on.source.read(cx).sidebar_preferences.can_edit() {
                self.show_notice(
                    crate::toast::ToastKind::Error,
                    "Sidebar is still syncing. Try again shortly.",
                    cx,
                );
                cx.notify();
                return false;
            }
            self.queue_sidebar_pin_write(on, key, SidebarPinChange::Group { change }, cx)
        }
    }

    pub(super) fn assign_thread_group(
        &mut self,
        on: &RowComputer,
        session_id: &str,
        group_id: Option<&str>,
        after: Option<String>,
        before: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        self.change_thread_group(
            on,
            ThreadGroupChange::Assign {
                session_id: session_id.to_owned(),
                group_id: group_id.map(str::to_owned),
                after,
                before,
            },
            cx,
        )
    }

    pub(super) fn open_add_to_thread_group_dialog(
        &mut self,
        on: &RowComputer,
        session_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(profile) = self.active_sidebar_pin_profile_key(on, cx) else {
            return;
        };
        self.close_chat_menu(cx);
        self.thread_group_menu = None;
        let current_group_id = self
            .thread_group_for_session(on, &session_id, cx)
            .map(|g| g.id);
        let input = cx.new(|cx| ComposerInput::new("Group name", cx));
        let events = cx.subscribe(&input, |this: &mut Shell, _, event, cx| {
            if matches!(event, ComposerInputEvent::Submitted) {
                this.submit_thread_group_dialog(cx);
            }
        });
        self.thread_group_dialog = Some(ThreadGroupDialog {
            computer: on.key.clone(),
            profile,
            mode: ThreadGroupDialogMode::Add {
                session_id,
                current_group_id,
            },
            input,
            focus_pending: true,
            _events: events,
        });
        cx.notify();
    }

    pub(super) fn open_edit_thread_group_dialog(
        &mut self,
        on: &RowComputer,
        group_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(profile) = self.active_sidebar_pin_profile_key(on, cx) else {
            return;
        };
        let Some(group) = self
            .active_thread_groups(on, cx)
            .into_iter()
            .find(|g| g.id == group_id)
        else {
            return;
        };
        self.thread_group_menu = None;
        let input = cx.new(|cx| ComposerInput::new("Group name", cx));
        input.update(cx, |input, cx| input.set_text(group.name.clone(), cx));
        let events = cx.subscribe(&input, |this: &mut Shell, _, event, cx| {
            if matches!(event, ComposerInputEvent::Submitted) {
                this.submit_thread_group_dialog(cx);
            }
        });
        self.thread_group_dialog = Some(ThreadGroupDialog {
            computer: on.key.clone(),
            profile,
            mode: ThreadGroupDialogMode::Edit {
                group_id,
                icon: group.icon,
                color: group.color,
            },
            input,
            focus_pending: true,
            _events: events,
        });
        cx.notify();
    }

    fn submit_thread_group_dialog(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.thread_group_dialog.as_ref() else {
            return;
        };
        let Some(on) = self.row_computer(&dialog.computer, cx) else {
            self.thread_group_dialog = None;
            return;
        };
        if self.active_sidebar_pin_profile_key(&on, cx).as_deref() != Some(dialog.profile.as_str())
        {
            self.thread_group_dialog = None;
            return;
        }
        let raw = dialog.input.read(cx).text().to_string();
        let Some(name) = normalize_thread_group_name(&raw) else {
            return;
        };
        let dialog = self.thread_group_dialog.take().unwrap();
        let ok = match &dialog.mode {
            ThreadGroupDialogMode::Add { session_id, .. } => {
                // Typing a listed unsettled group's name joins it; otherwise create a new group.
                let existing = self
                    .listed_thread_groups(&on, cx)
                    .into_iter()
                    .find(|g| g.name.eq_ignore_ascii_case(&name));
                if let Some(group) = existing {
                    self.assign_thread_group(&on, session_id, Some(&group.id), None, None, cx)
                } else {
                    self.change_thread_group(
                        &on,
                        ThreadGroupChange::Create {
                            id: format!("grp-{}", uuid::Uuid::new_v4()),
                            name,
                            icon: None,
                            color: None,
                            session_ids: vec![session_id.clone()],
                        },
                        cx,
                    )
                }
            }
            ThreadGroupDialogMode::Edit {
                group_id,
                icon,
                color,
            } => self.change_thread_group(
                &on,
                ThreadGroupChange::Update {
                    id: group_id.clone(),
                    name,
                    icon: icon.clone(),
                    color: color.clone(),
                },
                cx,
            ),
        };
        if !ok {
            self.thread_group_dialog = Some(dialog);
        }
        cx.notify();
    }

    /// Groups a thread can join: groups that have at least one non-settled,
    /// non-archived member (or newly created empty groups).
    pub(super) fn listed_thread_groups(&self, on: &RowComputer, cx: &App) -> Vec<ThreadGroup> {
        let now = Utc::now();
        let state = on.source.read(cx);
        let attention = state.attention_view();
        let mut groups: Vec<ThreadGroup> = self
            .active_thread_groups(on, cx)
            .into_iter()
            .filter(|group| {
                group.session_ids.is_empty()
                    || group.session_ids.iter().any(|sid| {
                        if sid.starts_with("cloud:") {
                            return true;
                        }
                        state
                            .chats
                            .iter()
                            .find(|chat| chat.id == *sid)
                            .is_some_and(|chat| {
                                !chat.archived
                                    && attention.own_state(sid, now)
                                        != zuse_protocol::AttentionState::Settled
                            })
                    })
            })
            .collect();
        groups.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        groups
    }

    fn group_member_ids_in_shelf(
        &self,
        on: &RowComputer,
        shelf: ActivityShelf,
        group_id: &str,
        cx: &App,
    ) -> Vec<String> {
        self.peek_activity_entries(on, self.settings.space_filter.as_deref(), cx)
            .into_iter()
            .filter(|e| e.shelf == shelf && e.group_id.as_deref() == Some(group_id))
            .map(|e| e.id.key())
            .collect()
    }

    pub(super) fn group_pin_action(
        &mut self,
        on: &RowComputer,
        shelf: ActivityShelf,
        group_id: &str,
        cx: &mut Context<Self>,
    ) {
        if shelf == ActivityShelf::Pinned {
            // Unpin every pinned member of this group (even across filters).
            let pins = self.active_sidebar_pins(on, cx);
            let members: Vec<String> = self
                .active_thread_groups(on, cx)
                .into_iter()
                .find(|g| g.id == group_id)
                .map(|g| g.session_ids)
                .unwrap_or_default();
            for id in members {
                if pins.iter().any(|p| p == &id) {
                    self.set_chat_pinned(on, id, false, cx);
                }
            }
        } else {
            for id in self.group_member_ids_in_shelf(on, shelf, group_id, cx) {
                self.set_chat_pinned(on, id, true, cx);
            }
        }
    }

    pub(super) fn group_settle_action(
        &mut self,
        on: &RowComputer,
        shelf: ActivityShelf,
        group_id: &str,
        cx: &mut Context<Self>,
    ) {
        let ids = self.group_member_ids_in_shelf(on, shelf, group_id, cx);
        for id in ids {
            if let Some(target) = self.attention_target_for_row(on, &id, cx) {
                if shelf == ActivityShelf::Settled {
                    self.reopen_attention(on, target, cx);
                } else {
                    self.change_attention(on, target, AttentionRequest::Settled, cx);
                }
            }
        }
    }

    pub(super) fn group_snooze_action(
        &mut self,
        on: &RowComputer,
        shelf: ActivityShelf,
        group_id: &str,
        until: DateTime<Utc>,
        cx: &mut Context<Self>,
    ) {
        for id in self.group_member_ids_in_shelf(on, shelf, group_id, cx) {
            if let Some(target) = self.attention_target_for_row(on, &id, cx) {
                self.change_attention(on, target, AttentionRequest::Snoozed(until), cx);
            }
        }
    }

    pub(super) fn group_wake_action(
        &mut self,
        on: &RowComputer,
        group_id: &str,
        cx: &mut Context<Self>,
    ) {
        for id in self.group_member_ids_in_shelf(on, ActivityShelf::Snoozed, group_id, cx) {
            if let Some(target) = self.attention_target_for_row(on, &id, cx) {
                self.reopen_attention(on, target, cx);
            }
        }
    }

    pub(super) fn new_thread_in_group(
        &mut self,
        on: &RowComputer,
        group_id: &str,
        cx: &mut Context<Self>,
    ) {
        let space_id = {
            let state = on.source.read(cx);
            self.active_thread_groups(on, cx)
                .into_iter()
                .find(|g| g.id == group_id)
                .and_then(|g| {
                    g.session_ids.iter().find_map(|sid| {
                        state
                            .chats
                            .iter()
                            .find(|c| c.id == *sid)
                            .and_then(|c| c.space_id.clone())
                    })
                })
        };
        self.pending_new_thread_group = Some((on.key.clone(), group_id.to_owned()));
        self.open_new_chat_in_project_on(&on.key, None, space_id, cx);
    }

    /// Assigns a freshly created chat to the group requested by "New thread in group".
    pub(super) fn maybe_assign_pending_thread_group(
        &mut self,
        on: &RowComputer,
        chat_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some((computer, group_id)) = self.pending_new_thread_group.as_ref() else {
            return;
        };
        if computer != &on.key {
            return;
        }
        if self.thread_group_for_session(on, chat_id, cx).is_some() {
            return;
        }
        let group_id = group_id.clone();
        self.pending_new_thread_group = None;
        self.assign_thread_group(on, chat_id, Some(&group_id), None, None, cx);
    }

    pub(super) fn drop_payload_on_thread_group(
        &mut self,
        payload: &SidebarSessionDrag,
        shelf: ActivityShelf,
        group_id: &str,
        before_session_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(on) = self.row_computer(&payload.computer, cx) else {
            self.cancel_sidebar_session_transfer(cx);
            return;
        };
        let takes_drops = matches!(
            shelf,
            ActivityShelf::Pinned | ActivityShelf::Active | ActivityShelf::Settled
        );
        if !takes_drops
            || self.active_sidebar_pin_profile_key(&on, cx).as_deref() != Some(&payload.profile_key)
        {
            self.cancel_sidebar_session_transfer(cx);
            return;
        }
        self.cancel_sidebar_session_transfer(cx);
        let chat_id = payload.chat_id.clone();
        let before = before_session_id.filter(|b| b != &chat_id);
        self.assign_thread_group(&on, &chat_id, Some(group_id), None, before, cx);
        // Match the destination shelf (Pin / Active / Settle) as well.
        self.drop_on_activity_shelf(&on, &chat_id, shelf, cx);
    }

    pub(super) fn drop_group_on_activity_shelf(
        &mut self,
        payload: &SidebarGroupDrag,
        shelf: ActivityShelf,
        cx: &mut Context<Self>,
    ) {
        let Some(on) = self.row_computer(&payload.computer, cx) else {
            return;
        };
        if self.active_sidebar_pin_profile_key(&on, cx).as_deref() != Some(&payload.profile_key) {
            return;
        }
        match shelf {
            ActivityShelf::Pinned => {
                if payload.shelf != ActivityShelf::Pinned {
                    self.group_pin_action(&on, payload.shelf, &payload.group_id, cx);
                }
            }
            ActivityShelf::Active => {
                if payload.shelf == ActivityShelf::Pinned {
                    self.group_pin_action(&on, ActivityShelf::Pinned, &payload.group_id, cx);
                } else if payload.shelf == ActivityShelf::Settled {
                    self.group_settle_action(&on, ActivityShelf::Settled, &payload.group_id, cx);
                } else if payload.shelf == ActivityShelf::Snoozed {
                    self.group_wake_action(&on, &payload.group_id, cx);
                }
            }
            ActivityShelf::Settled => {
                if payload.shelf != ActivityShelf::Settled {
                    self.group_settle_action(&on, payload.shelf, &payload.group_id, cx);
                }
            }
            ActivityShelf::Working | ActivityShelf::Snoozed => {}
        }
    }

    pub(super) fn render_thread_group_header(
        &mut self,
        on: &RowComputer,
        shelf: ActivityShelf,
        group: &ThreadGroup,
        member_count: usize,
        collapsed_status: Option<ChatIndicator>,
        collapsed: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let group_id = group.id.clone();
        let computer = on.key.clone();
        let profile_key = self.active_sidebar_pin_profile_key(on, cx);
        let accent = thread_group_accent(group.color.as_deref());
        let icon_path = thread_group_icon_path(group.icon.as_deref());
        let menu_open = self
            .thread_group_menu
            .as_ref()
            .is_some_and(|(c, s, gid, _)| c == &computer && *s == shelf && gid == &group_id);
        let group_hover_name = SharedString::from(format!("tg-{}-{}", shelf.key(), group_id));
        let chevron = self.sidebar_disclosure_chevron(
            &format!("tg:{}:{group_id}", shelf.key()),
            !collapsed,
            theme,
        );

        let right_badge: AnyElement =
            if let Some(ind) = collapsed.then_some(collapsed_status).flatten() {
                let dot_color = match ind {
                    ChatIndicator::AwaitingInput => theme.warning,
                    ChatIndicator::Working => theme.accent,
                    ChatIndicator::Errored => theme.danger,
                    ChatIndicator::Completed => theme.success,
                    ChatIndicator::Idle => theme.text_muted,
                };
                div()
                    .size(px(7.0))
                    .rounded_full()
                    .bg(dot_color)
                    .into_any_element()
            } else {
                div()
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.text_muted)
                    .child(member_count.to_string())
                    .into_any_element()
            };

        let mut header = div()
            .id(SharedString::from(format!(
                "thread-group-{}-{group_id}",
                shelf.key()
            )))
            .group(group_hover_name.clone())
            .relative()
            .h(px(THREAD_GROUP_HEADER_HEIGHT))
            .w_full()
            .pl(px(6.0))
            .pr(px(8.0))
            .rounded(px(7.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .cursor_pointer()
            .hover(|s| {
                s.bg(accent
                    .map(|c| c.opacity(0.06))
                    .unwrap_or_else(|| theme.element_hover))
            })
            .on_click({
                let gid = group_id.clone();
                cx.listener(move |this, _, _, cx| {
                    this.toggle_thread_group(shelf, &gid, cx);
                })
            })
            .on_mouse_down(MouseButton::Right, {
                let comp = computer.clone();
                let gid = group_id.clone();
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.thread_group_menu =
                        Some((comp.clone(), shelf, gid.clone(), event.position));
                    cx.stop_propagation();
                    cx.notify();
                })
            })
            .on_drop::<SidebarSessionDrag>({
                let gid = group_id.clone();
                cx.listener(move |this, payload: &SidebarSessionDrag, _, cx| {
                    cx.stop_propagation();
                    this.drop_payload_on_thread_group(payload, shelf, &gid, None, cx);
                })
            })
            .child(chevron)
            .when_some(icon_path, |el, path| {
                el.child(
                    icon(path)
                        .size(px(14.0))
                        .text_color(accent.unwrap_or(theme.text_muted)),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::typography::text_sm())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(SharedString::from(group.name.clone())),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .when(!menu_open, |el| {
                        el.group_hover(group_hover_name.clone(), |s| s.opacity(0.0))
                    })
                    .when(menu_open, |el| el.opacity(0.0))
                    .child(right_badge),
            )
            .child(
                div()
                    .id(SharedString::from(format!(
                        "thread-group-menu-{}-{group_id}",
                        shelf.key()
                    )))
                    .absolute()
                    .right(px(4.0))
                    .size(px(22.0))
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .opacity(if menu_open { 1.0 } else { 0.0 })
                    .group_hover(group_hover_name, |s| s.opacity(1.0))
                    .hover(|s| s.bg(theme.element_active))
                    .on_click({
                        let comp = computer.clone();
                        let gid = group_id.clone();
                        cx.listener(move |this, event: &ClickEvent, _, cx| {
                            this.thread_group_menu =
                                Some((comp.clone(), shelf, gid.clone(), event.position()));
                            cx.stop_propagation();
                            cx.notify();
                        })
                    })
                    .child(
                        icon(icons::MORE_HORIZONTAL)
                            .size(px(14.0))
                            .text_color(theme.text_muted),
                    ),
            );

        if let Some(profile_key) = profile_key {
            let drag = SidebarGroupDrag {
                computer,
                profile_key,
                shelf,
                group_id,
                label: SharedString::from(group.name.clone()),
            };
            header = header.on_drag(drag, |drag, _, _, cx| {
                let label = drag.label.clone();
                cx.new(|_| SidebarDragPreview { label })
            });
        }

        header.into_any_element()
    }

    pub(super) fn render_thread_group_overlays(
        &mut self,
        viewport: Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = Theme::of(cx).for_popup();
        let mut overlays = Vec::new();

        if let Some((computer, shelf, group_id, position)) = self.thread_group_menu.clone() {
            let Some(on) = self.row_computer(&computer, cx) else {
                self.thread_group_menu = None;
                return overlays;
            };
            if !self
                .active_thread_groups(&on, cx)
                .iter()
                .any(|g| g.id == group_id)
            {
                self.thread_group_menu = None;
                return overlays;
            }
            let pinned = shelf == ActivityShelf::Pinned;
            let settled = shelf == ActivityShelf::Settled;
            let snoozed = shelf == ActivityShelf::Snoozed;
            let pinnable = !settled && !snoozed;

            let mut card = popover::popover_card(&theme)
                .w(px(200.0))
                .flex()
                .flex_col()
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.thread_group_menu = None;
                    cx.notify();
                }));

            // New thread in group
            {
                let comp = computer.clone();
                let gid = group_id.clone();
                card = card.child(
                    popover::menu_row(&theme, false, "tg-menu-new")
                        .id("tg-menu-new")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.thread_group_menu = None;
                            this.on_row_computer(&comp, cx, |this, on, cx| {
                                this.new_thread_in_group(on, &gid, cx);
                            });
                        }))
                        .child(
                            icon(icons::PEN_NEW_SQUARE)
                                .size(px(15.0))
                                .text_color(theme.text_muted),
                        )
                        .child("New thread in group"),
                );
            }
            card = card.child(popover::menu_separator());

            if pinnable {
                let comp = computer.clone();
                let gid = group_id.clone();
                card = card.child(
                    popover::menu_row(&theme, false, "tg-menu-pin")
                        .id("tg-menu-pin")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.thread_group_menu = None;
                            this.on_row_computer(&comp, cx, |this, on, cx| {
                                this.group_pin_action(on, shelf, &gid, cx);
                            });
                        }))
                        .child(icon(icons::PIN).size(px(15.0)).text_color(theme.text_muted))
                        .child(if pinned { "Unpin group" } else { "Pin group" }),
                );
            }

            {
                let comp = computer.clone();
                let gid = group_id.clone();
                card = card.child(
                    popover::menu_row(&theme, false, "tg-menu-settle")
                        .id("tg-menu-settle")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.thread_group_menu = None;
                            this.on_row_computer(&comp, cx, |this, on, cx| {
                                this.group_settle_action(on, shelf, &gid, cx);
                            });
                        }))
                        .child(
                            icon(if settled {
                                icons::ARROW_UP_RIGHT
                            } else {
                                icons::CHECK_CIRCLE
                            })
                            .size(px(15.0))
                            .text_color(theme.text_muted),
                        )
                        .child(if settled {
                            "Reopen group"
                        } else {
                            "Settle group"
                        }),
                );
            }

            if snoozed {
                let comp = computer.clone();
                let gid = group_id.clone();
                card = card.child(
                    popover::menu_row(&theme, false, "tg-menu-wake")
                        .id("tg-menu-wake")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.thread_group_menu = None;
                            this.on_row_computer(&comp, cx, |this, on, cx| {
                                this.group_wake_action(on, &gid, cx);
                            });
                        }))
                        .child(
                            icon(icons::CLOCK_CIRCLE)
                                .size(px(15.0))
                                .text_color(theme.text_muted),
                        )
                        .child("Wake group"),
                );
            } else {
                let comp1 = computer.clone();
                let gid1 = group_id.clone();
                let comp2 = computer.clone();
                let gid2 = group_id.clone();
                card = card
                    .child(
                        popover::menu_row(&theme, false, "tg-menu-snooze-1h")
                            .id("tg-menu-snooze-1h")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.thread_group_menu = None;
                                let until = Utc::now() + chrono::TimeDelta::hours(1);
                                this.on_row_computer(&comp1, cx, |this, on, cx| {
                                    this.group_snooze_action(on, shelf, &gid1, until, cx);
                                });
                            }))
                            .child(
                                icon(icons::CLOCK_CIRCLE)
                                    .size(px(15.0))
                                    .text_color(theme.text_muted),
                            )
                            .child("Snooze group (1 hour)"),
                    )
                    .child(
                        popover::menu_row(&theme, false, "tg-menu-snooze-tomorrow")
                            .id("tg-menu-snooze-tomorrow")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.thread_group_menu = None;
                                let until = attention::tomorrow_morning(chrono::Local::now());
                                this.on_row_computer(&comp2, cx, |this, on, cx| {
                                    this.group_snooze_action(on, shelf, &gid2, until, cx);
                                });
                            }))
                            .child(
                                icon(icons::CLOCK_CIRCLE)
                                    .size(px(15.0))
                                    .text_color(theme.text_muted),
                            )
                            .child("Snooze until tomorrow"),
                    );
            }

            card = card.child(popover::menu_separator());
            {
                let comp = computer.clone();
                let gid = group_id.clone();
                card = card.child(
                    popover::menu_row(&theme, false, "tg-menu-edit")
                        .id("tg-menu-edit")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.thread_group_menu = None;
                            this.on_row_computer(&comp, cx, |this, on, cx| {
                                this.open_edit_thread_group_dialog(on, gid.clone(), cx);
                            });
                        }))
                        .child(icon(icons::PEN).size(px(15.0)).text_color(theme.text_muted))
                        .child("Edit group…"),
                );
            }
            {
                let comp = computer.clone();
                let gid = group_id.clone();
                card = card.child(
                    popover::menu_row(&theme, false, "tg-menu-ungroup")
                        .id("tg-menu-ungroup")
                        .text_color(theme.danger)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.thread_group_menu = None;
                            this.on_row_computer(&comp, cx, |this, on, cx| {
                                this.change_thread_group(
                                    on,
                                    ThreadGroupChange::Dissolve { id: gid.clone() },
                                    cx,
                                );
                            });
                        }))
                        .child(icon(icons::CLOSE).size(px(15.0)).text_color(theme.danger))
                        .child("Ungroup threads"),
                );
            }

            overlays.push(popover::menu_at(
                "thread-group-context-menu",
                position,
                card.into_any_element(),
                None,
            ));
        }

        if let Some(dialog) = &mut self.thread_group_dialog {
            if std::mem::take(&mut dialog.focus_pending) {
                window.focus(&dialog.input.focus_handle(cx), cx);
            }
            let computer = dialog.computer.clone();
            let input = dialog.input.clone();
            let name = input.read(cx).text().to_string();
            let valid = normalize_thread_group_name(&name).is_some();
            let is_edit = matches!(dialog.mode, ThreadGroupDialogMode::Edit { .. });
            let edit_icon = match &dialog.mode {
                ThreadGroupDialogMode::Edit { icon, .. } => icon.clone(),
                _ => None,
            };
            let edit_color = match &dialog.mode {
                ThreadGroupDialogMode::Edit { color, .. } => color.clone(),
                _ => None,
            };
            let add_target = match &dialog.mode {
                ThreadGroupDialogMode::Add {
                    session_id,
                    current_group_id,
                } => Some((session_id.clone(), current_group_id.clone())),
                _ => None,
            };
            let existing_groups = if add_target.is_some() {
                self.row_computer(&computer, cx)
                    .map(|on| self.listed_thread_groups(&on, cx))
                    .unwrap_or_default()
            } else {
                Vec::new()
            };

            let mut card = popover::dialog_card(&theme)
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" {
                        this.thread_group_dialog = None;
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(popover::dialog_title(
                            &theme,
                            if is_edit {
                                "Edit group"
                            } else if add_target.as_ref().is_some_and(|(_, cur)| cur.is_some()) {
                                "Move to group"
                            } else {
                                "Add to group"
                            },
                        ))
                        .child(
                            div()
                                .id("tg-dialog-close")
                                .size(px(24.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.thread_group_dialog = None;
                                    cx.notify();
                                }))
                                .child(
                                    icon(icons::CLOSE)
                                        .size(px(16.0))
                                        .text_color(theme.text_muted),
                                ),
                        ),
                )
                .child(
                    div()
                        .mt(px(12.0))
                        .child(popover::dialog_field(input.into_any_element())),
                );

            if let Some((session_id, current_group_id)) = add_target
                && !existing_groups.is_empty()
            {
                let mut list = div()
                    .id("thread-group-pick-list")
                    .mt(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .max_h(px(200.0))
                    .overflow_y_scroll();
                for group in existing_groups {
                    if current_group_id.as_deref() == Some(group.id.as_str()) {
                        continue;
                    }
                    let comp = computer.clone();
                    let sid = session_id.clone();
                    let gid = group.id.clone();
                    let accent = thread_group_accent(group.color.as_deref());
                    let ipath = thread_group_icon_path(group.icon.as_deref());
                    list = list.child(
                        popover::menu_row(&theme, false, format!("tg-pick-{}", group.id))
                            .id(SharedString::from(format!("tg-pick-{}", group.id)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.thread_group_dialog = None;
                                this.on_row_computer(&comp, cx, |this, on, cx| {
                                    this.assign_thread_group(on, &sid, Some(&gid), None, None, cx);
                                });
                            }))
                            .when_some(ipath, |el, path| {
                                el.child(
                                    icon(path)
                                        .size(px(14.0))
                                        .text_color(accent.unwrap_or(theme.text_muted)),
                                )
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .truncate()
                                    .child(SharedString::from(group.name)),
                            ),
                    );
                }
                card = card.child(list);
            }

            if is_edit {
                // Color swatches
                let mut colors_row = div()
                    .mt(px(14.0))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.0));
                colors_row = colors_row.child(
                    div()
                        .id("tg-color-none")
                        .size(px(20.0))
                        .rounded_full()
                        .border_1()
                        .border_color(if edit_color.is_none() {
                            theme.accent
                        } else {
                            theme.border
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(ThreadGroupDialog {
                                mode: ThreadGroupDialogMode::Edit { color, .. },
                                ..
                            }) = &mut this.thread_group_dialog
                            {
                                *color = None;
                                cx.notify();
                            }
                        }))
                        .child(
                            icon(icons::CLOSE)
                                .size(px(10.0))
                                .text_color(theme.text_muted),
                        ),
                );
                for key in THREAD_GROUP_COLORS {
                    let selected = edit_color.as_deref() == Some(key);
                    let swatch = thread_group_accent(Some(key)).unwrap_or(theme.accent);
                    colors_row = colors_row.child(
                        div()
                            .id(SharedString::from(format!("tg-color-{key}")))
                            .size(px(20.0))
                            .rounded_full()
                            .bg(swatch)
                            .border_2()
                            .border_color(if selected {
                                theme.text
                            } else {
                                gpui::transparent_black()
                            })
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(ThreadGroupDialog {
                                    mode: ThreadGroupDialogMode::Edit { color, .. },
                                    ..
                                }) = &mut this.thread_group_dialog
                                {
                                    *color = Some(key.to_owned());
                                    cx.notify();
                                }
                            })),
                    );
                }
                card = card.child(colors_row);

                // Icon grid
                let mut icons_row = div()
                    .mt(px(12.0))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(4.0));
                icons_row = icons_row.child(
                    div()
                        .id("tg-icon-none")
                        .size(px(28.0))
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(if edit_icon.is_none() {
                            theme.accent
                        } else {
                            theme.border
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(ThreadGroupDialog {
                                mode: ThreadGroupDialogMode::Edit { icon, .. },
                                ..
                            }) = &mut this.thread_group_dialog
                            {
                                *icon = None;
                                cx.notify();
                            }
                        }))
                        .child(
                            icon(icons::CLOSE)
                                .size(px(12.0))
                                .text_color(theme.text_muted),
                        ),
                );
                let preview_color =
                    thread_group_accent(edit_color.as_deref()).unwrap_or(theme.text);
                for &(key, path) in THREAD_GROUP_ICONS {
                    let selected = edit_icon.as_deref() == Some(key);
                    icons_row = icons_row.child(
                        div()
                            .id(SharedString::from(format!("tg-icon-{key}")))
                            .size(px(28.0))
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(if selected {
                                theme.accent
                            } else {
                                gpui::transparent_black()
                            })
                            .bg(if selected {
                                theme.element_active
                            } else {
                                gpui::transparent_black()
                            })
                            .hover(|s| s.bg(theme.element_hover))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(ThreadGroupDialog {
                                    mode: ThreadGroupDialogMode::Edit { icon, .. },
                                    ..
                                }) = &mut this.thread_group_dialog
                                {
                                    *icon = Some(key.to_owned());
                                    cx.notify();
                                }
                            }))
                            .child(icon(path).size(px(15.0)).text_color(preview_color)),
                    );
                }
                card = card.child(icons_row);
            }

            card = card.child(
                popover::dialog_footer(&theme)
                    .child(
                        popover::btn_ghost(&theme, "Cancel", "tg-cancel")
                            .id("tg-cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.thread_group_dialog = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        popover::btn_primary(&theme, if is_edit { "Save" } else { "Create group" })
                            .id("tg-save")
                            .opacity(if valid { 1.0 } else { 0.5 })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.submit_thread_group_dialog(cx);
                            })),
                    ),
            );

            overlays.push(popover::modal(
                "thread-group-dialog",
                viewport,
                card.into_any_element(),
            ));
        }

        overlays
    }
}

struct SidebarDragPreview {
    label: SharedString,
}

impl Render for SidebarDragPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx);
        div()
            .px(px(10.0))
            .py(px(6.0))
            .rounded(px(6.0))
            .bg(theme.surface)
            .border_1()
            .border_color(theme.border)
            .text_size(crate::typography::text_sm())
            .text_color(theme.text)
            .child(self.label.clone())
    }
}
