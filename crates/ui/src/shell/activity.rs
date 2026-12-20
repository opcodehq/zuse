//! The optional Activity sidebar (`settings.sidebar_layout`): one unified
//! list instead of the Standard project/device tree. Pinned and Active are
//! cards on top; the Working, Snoozed and Settled shelves collapse below
//! (Snoozed and Settled as compact rows). Shelves and the Working exit grace
//! come from [`zuse_protocol::activity`], shared with the browser.
//!
//! Drops carry intent: Pinned pins (waking a quiet thread), Active unpins and
//! wakes, Settled settles. Working is automatic and Snoozed needs a time, so
//! they take no drops (the row menu snoozes).
use super::sidebar_model::CloudRow;
use super::*;
use std::collections::HashSet;
use zuse_protocol::activity::{
    ActivityShelf, SidebarLayout, active_rank, activity_signals_on_hosts, shelf as shelf_for,
};
use zuse_protocol::{AttentionRequest, AttentionState, ChatIndicator, collapsed_group_indicator};

/// One classified Activity entry.
pub(super) struct ActivityEntry {
    pub status: ChatIndicator,
    pub id: RowId,
    pub source: ActivitySource,
    pub project_key: Option<String>,
    pub group_id: Option<String>,
    pub shelf: ActivityShelf,
    /// The attention state `shelf` was chosen from; the row's label reads
    /// this same snapshot, so a deadline passing mid-render can't split them.
    pub attention: AttentionState,
    pub rank: i64,
}

pub(super) enum ActivitySource {
    Chat(zuse_protocol::Chat),
    Cloud(CloudRow),
}

impl ActivityEntry {
    /// Whether this entry is the open thread on its computer `on`.
    pub(super) fn selected(&self, shell: &Shell, on: &RowComputer, cx: &App) -> bool {
        match &self.source {
            ActivitySource::Chat(_) => shell
                .front_thread_on(on, cx)
                .is_some_and(|thread| self.id == *thread),
            ActivitySource::Cloud(row) => on.is_local() && shell.cloud_row_selected(row, cx),
        }
    }
}

impl Shell {
    pub(super) fn sidebar_activity(&self) -> bool {
        self.settings.sidebar_layout == SidebarLayout::Activity
    }

    pub(super) fn shelf_collapsed(&self, shelf: ActivityShelf) -> bool {
        match shelf {
            ActivityShelf::Pinned => false,
            _ => self
                .settings
                .sidebar_collapsed_shelves
                .iter()
                .any(|key| key == shelf.key()),
        }
    }

    pub(super) fn toggle_activity_shelf(&mut self, shelf: ActivityShelf, cx: &mut Context<Self>) {
        if shelf == ActivityShelf::Pinned {
            self.pinned_open = !self.pinned_open;
        } else {
            let shelves = &mut self.settings.sidebar_collapsed_shelves;
            if let Some(index) = shelves.iter().position(|key| key == shelf.key()) {
                shelves.remove(index);
            } else {
                shelves.push(shelf.key().to_owned());
            }
            self.schedule_save(cx);
        }
        cx.notify();
    }

    /// Switch layouts. Nothing else changes: organization, pins, sections,
    /// collapsed projects and the open conversation all stay.
    pub(super) fn set_sidebar_layout(&mut self, layout: SidebarLayout, cx: &mut Context<Self>) {
        self.pull_settings(cx);
        if self.settings.sidebar_layout == layout {
            return;
        }
        self.cancel_sidebar_session_transfer(cx);
        self.settings.sidebar_layout = layout;
        self.clear_sidebar_resorts();
        self.schedule_save(cx);
        self.sync_computer_sidebar_layout(cx);
        cx.notify();
    }

    /// Classify every entry into its shelf, in display order. Observing
    /// advances the local tracker (reset with the account scope).
    pub(super) fn activity_entries(
        &mut self,
        on: &RowComputer,
        cx: &mut Context<Self>,
    ) -> Vec<ActivityEntry> {
        let filter = self.settings.space_filter.clone();
        self.activity_entries_for_filter(on, filter.as_deref(), cx)
    }

    pub(super) fn activity_entries_for_filter(
        &mut self,
        on: &RowComputer,
        filter: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Vec<ActivityEntry> {
        let generation = on.source.read(cx).runtime_generation;
        let rows = self.rows_of(&on.key);
        let mut tracker = std::mem::take(&mut rows.activity_tracker);
        if rows.activity_generation != generation {
            tracker.reset();
            rows.activity_generation = generation;
            self.activity_settled_limit = 10;
        }
        let entries = self.project_activity_entries(on, &mut tracker, filter, cx);
        self.rows_of(&on.key).activity_tracker = tracker;
        entries
    }

    fn project_activity_entries(
        &self,
        on: &RowComputer,
        tracker: &mut zuse_protocol::activity::ActivityTracker,
        filter: Option<&str>,
        cx: &App,
    ) -> Vec<ActivityEntry> {
        let now = Utc::now();
        let pins = self.active_sidebar_pins(on, cx);
        let groups = self.active_thread_groups(on, cx);
        let mut group_of: std::collections::HashMap<String, (String, usize)> =
            std::collections::HashMap::new();
        for group in &groups {
            for (index, sid) in group.session_ids.iter().enumerate() {
                group_of
                    .entry(sid.clone())
                    .or_insert_with(|| (group.id.clone(), index));
            }
        }
        let selected_filter = filter.and_then(|id| self.sidebar_filter_space(id, cx));
        let local_filter = self.computer_project_filter(on, filter, cx);
        let state = on.source.read(cx);
        if self
            .rows_ref(&on.key)
            .is_none_or(|rows| rows.activity_generation != state.runtime_generation)
        {
            tracker.reset();
        }
        let attention = state.attention_view();
        // Every candidate is tracked, even ones the project filter hides: a
        // thread that finishes while hidden keeps its Working grace and return
        // order. Only threads that leave the candidates are forgotten.
        let candidates: Vec<(ChatIndicator, &zuse_protocol::Chat)> = state
            .activity_entries(now, None)
            .into_iter()
            .filter(|(_, chat)| self.sidebar_owns_device(state, &chat.device_id))
            .collect();
        let cloud_rows = self.cloud_activity_rows(cx);
        let mut keep: HashSet<&str> = candidates
            .iter()
            .map(|(_, chat)| chat.id.as_str())
            .collect();
        let cloud_ids: Vec<String> = cloud_rows.iter().map(|row| row.id.key()).collect();
        keep.extend(cloud_ids.iter().map(String::as_str));
        tracker.retain(|id| keep.contains(id));
        let signals = activity_signals_on_hosts(&state.chats, &state.sessions, now, |id| {
            state.device_online(id, now)
        });
        let in_filter = state.project_filter(local_filter.as_deref());
        let mut rows: Vec<(ChatIndicator, zuse_protocol::Chat)> = Vec::new();
        for (status, chat) in candidates {
            if in_filter(chat) {
                rows.push((status, chat.clone()));
            } else {
                tracker.observe(
                    &chat.id,
                    signals.get(&chat.id).copied().unwrap_or_default(),
                    now,
                );
            }
        }
        let mut entries: Vec<ActivityEntry> = rows
            .into_iter()
            .map(|(status, chat)| {
                let signal = signals.get(&chat.id).copied().unwrap_or_default();
                let status = if signal.running && !signal.urgent {
                    ChatIndicator::Working
                } else if signal.urgent && status != ChatIndicator::Errored {
                    ChatIndicator::AwaitingInput
                } else if !signal.running && !signal.urgent && status == ChatIndicator::Working {
                    if chat.unseen() {
                        ChatIndicator::Completed
                    } else {
                        ChatIndicator::Idle
                    }
                } else {
                    status
                };
                let seen = tracker.observe(&chat.id, signal, now);
                let own = attention.own_state(&chat.id, now);
                let pin = pins.iter().position(|id| id == &chat.id);
                let group_id = group_of.get(&chat.id).map(|(gid, _)| gid.clone());
                let shelf = shelf_for(
                    own,
                    pin.is_some(),
                    seen.working && self.settings.sidebar_show_working && group_id.is_none(),
                );
                let activity = chat.last_message_at.unwrap_or(chat.created_at);
                let rank = match (shelf, own) {
                    (ActivityShelf::Pinned, _) => -(pin.unwrap_or(0) as i64),
                    (ActivityShelf::Active, _) => active_rank(Some(activity), seen.returned_at),
                    (ActivityShelf::Snoozed, AttentionState::Snoozed { until }) => {
                        -until.timestamp_millis()
                    }
                    _ => activity.timestamp_millis(),
                };
                ActivityEntry {
                    status,
                    id: RowId::Chat(chat.id.clone()),
                    project_key: chat
                        .space_id
                        .as_deref()
                        .and_then(|id| state.space_row(id))
                        .map(super::remote_workspaces::shared_project_key),
                    group_id,
                    source: ActivitySource::Chat(chat),
                    shelf,
                    attention: own,
                    rank,
                }
            })
            .collect();
        let filter_key = selected_filter
            .as_ref()
            .map(super::remote_workspaces::shared_project_key);
        for (row, id) in cloud_rows.into_iter().zip(cloud_ids) {
            let status = self.cloud_row_status(&row, cx);
            let seen = tracker.observe(
                &id,
                zuse_protocol::activity::Signal {
                    running: status == ChatIndicator::Working,
                    urgent: matches!(
                        status,
                        ChatIndicator::AwaitingInput | ChatIndicator::Errored
                    ),
                },
                now,
            );
            let own = row.attention(state.attention_entries(), now);
            let pin = pins.iter().position(|pin| pin == &id);
            let group_id = group_of.get(&id).map(|(gid, _)| gid.clone());
            let shelf = shelf_for(
                own,
                pin.is_some(),
                seen.working && self.settings.sidebar_show_working && group_id.is_none(),
            );
            let at = chrono::DateTime::from_timestamp_millis(row.updated()).unwrap_or(now);
            let project_key = self.cloud_activity_project_key(&row, cx);
            if filter.is_some() && (filter_key.is_none() || project_key != filter_key) {
                continue;
            }
            let rank = match (shelf, own) {
                (ActivityShelf::Pinned, _) => -(pin.unwrap_or_default() as i64),
                (ActivityShelf::Active, _) => active_rank(Some(at), seen.returned_at),
                (ActivityShelf::Snoozed, AttentionState::Snoozed { until }) => {
                    -until.timestamp_millis()
                }
                _ => at.timestamp_millis(),
            };
            entries.push(ActivityEntry {
                id: row.id.clone(),
                source: ActivitySource::Cloud(row),
                project_key,
                group_id,
                status,
                shelf,
                attention: own,
                rank,
            });
        }
        // Any pinned non-quiet member keeps the group's other Active members in Pinned.
        let pinned_groups: HashSet<String> = entries
            .iter()
            .filter(|e| e.shelf == ActivityShelf::Pinned)
            .filter_map(|e| e.group_id.clone())
            .collect();
        if !pinned_groups.is_empty() {
            for entry in &mut entries {
                if entry.shelf == ActivityShelf::Active
                    && entry
                        .group_id
                        .as_ref()
                        .is_some_and(|gid| pinned_groups.contains(gid))
                {
                    entry.shelf = ActivityShelf::Pinned;
                }
            }
        }
        entries.sort_by(|a, b| {
            a.shelf
                .cmp(&b.shelf)
                .then(b.rank.cmp(&a.rank))
                .then_with(|| a.id.key().cmp(&b.id.key()))
        });
        cluster_grouped_entries(entries, &group_of)
    }

    /// Every Activity entry, as [`Self::activity_entries_for_filter`] lists
    /// them, without advancing the tracker.
    pub(super) fn peek_activity_entries(
        &self,
        on: &RowComputer,
        filter: Option<&str>,
        cx: &App,
    ) -> Vec<ActivityEntry> {
        let mut tracker = self
            .rows_ref(&on.key)
            .map(|rows| rows.activity_tracker.clone())
            .unwrap_or_default();
        self.project_activity_entries(on, &mut tracker, filter, cx)
    }

    pub(super) fn activity_visible_order(&self, on: &RowComputer, cx: &App) -> Vec<RowId> {
        let entries = self.peek_activity_entries(on, self.settings.space_filter.as_deref(), cx);
        self.activity_order(on, &entries, cx)
    }

    /// The rows a jump or cycle reaches, which are the rows drawn.
    fn activity_order(&self, on: &RowComputer, entries: &[ActivityEntry], cx: &App) -> Vec<RowId> {
        let shown = self.activity_shown_grouped(entries.iter().map(|e| {
            (
                e.shelf,
                e.group_id.as_deref(),
                e.selected(self, on, cx),
            )
        }));
        entries
            .iter()
            .zip(shown)
            .filter(|(_, shown)| *shown)
            .map(|(entry, _)| entry.id.clone())
            .collect()
    }

    /// Which of `entries` (their shelf and whether each is the open thread)
    /// show: every open shelf's, Settled a page at a time, and the open
    /// thread even in a collapsed shelf or past the page, Active aside.
    pub(super) fn activity_shown(
        &self,
        entries: impl IntoIterator<Item = (ActivityShelf, bool)>,
    ) -> Vec<bool> {
        self.activity_shown_grouped(entries.into_iter().map(|(shelf, sel)| (shelf, None, sel)))
    }

    fn activity_shown_grouped<'a>(
        &self,
        entries: impl IntoIterator<Item = (ActivityShelf, Option<&'a str>, bool)>,
    ) -> Vec<bool> {
        let mut settled = 0;
        entries
            .into_iter()
            .map(|(shelf, group_id, selected)| {
                if shelf == ActivityShelf::Settled {
                    settled += 1;
                }
                let group_collapsed = group_id
                    .is_some_and(|gid| self.thread_group_collapsed(shelf, gid));
                if selected {
                    return true;
                }
                if self.shelf_collapsed(shelf) || group_collapsed {
                    return false;
                }
                shelf != ActivityShelf::Settled || settled <= self.activity_settled_limit
            })
            .collect()
    }

    pub(super) fn reveal_activity_chat(
        &mut self,
        on: &RowComputer,
        chat_id: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(entry) = self
            .activity_entries(on, cx)
            .into_iter()
            .find(|entry| entry.id == *chat_id)
        else {
            self.show_notice(
                crate::toast::ToastKind::Error,
                "Unarchive this session or clear the project filter to rename it",
                cx,
            );
            return false;
        };
        if self.shelf_collapsed(entry.shelf) {
            self.toggle_activity_shelf(entry.shelf, cx);
        }
        if self.settings.sidebar_collapsed {
            self.toggle_sidebar(cx);
        }
        cx.notify();
        true
    }

    /// Redraw once at the nearest Working exit deadline; nothing else ticks.
    pub(super) fn schedule_activity_wake(&mut self, on: &RowComputer, cx: &mut Context<Self>) {
        let rows = self.rows_of(&on.key);
        let Some(at) = rows.activity_tracker.next_wake(Utc::now()) else {
            rows.activity_wake = None;
            return;
        };
        if rows
            .activity_wake
            .as_ref()
            .is_some_and(|(due, _)| *due == at)
        {
            return;
        }
        let wait = (at - Utc::now()).to_std().unwrap_or_default() + Duration::from_millis(30);
        let key = on.key.clone();
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |shell, cx| {
                shell.rows_of(&key).activity_wake = None;
                cx.notify();
            })
            .ok();
        });
        self.rows_of(&on.key).activity_wake = Some((at, task));
    }

    /// What a drop on `shelf` means for `chat_id`.
    /// A drop on a shelf heading or body. Only Pinned, Active and Settled
    /// take drops, and only from a drag that began in the profile still
    /// shown: one from another account or organization changes nothing.
    pub(super) fn drop_payload_on_activity_shelf(
        &mut self,
        payload: &SidebarSessionDrag,
        shelf: ActivityShelf,
        cx: &mut Context<Self>,
    ) {
        // A dragged row changes its own computer's pins and attention.
        let Some(on) = &self.row_computer(&payload.computer, cx) else {
            self.cancel_sidebar_session_transfer(cx);
            return;
        };
        let takes_drops = matches!(
            shelf,
            ActivityShelf::Pinned | ActivityShelf::Active | ActivityShelf::Settled
        );
        if takes_drops
            && self.active_sidebar_pin_profile_key(on, cx).as_deref() == Some(&payload.profile_key)
        {
            // Dropping a grouped thread onto a shelf outside any group removes it from its group.
            if self.thread_group_for_session(on, &payload.chat_id, cx).is_some() {
                self.assign_thread_group(on, &payload.chat_id, None, None, None, cx);
            }
            self.drop_on_activity_shelf(on, &payload.chat_id, shelf, cx);
        } else {
            self.cancel_sidebar_session_transfer(cx);
        }
    }

    pub(super) fn drop_on_activity_shelf(
        &mut self,
        on: &RowComputer,
        chat_id: &str,
        shelf: ActivityShelf,
        cx: &mut Context<Self>,
    ) {
        self.cancel_sidebar_session_transfer(cx);
        let now = Utc::now();
        let target = self.attention_target_for_row(on, chat_id, cx);
        let state = on.source.read(cx);
        let quiet = target
            .as_ref()
            .and_then(|target| state.attention_policy(target))
            .is_some_and(|policy| policy.quiet(now))
            || state.attention_view().own_state(chat_id, now).quiet();
        match shelf {
            ActivityShelf::Settled => {
                if let Some(target) = target {
                    self.change_attention(on, target, AttentionRequest::Settled, cx);
                }
                return;
            }
            ActivityShelf::Pinned => self.set_chat_pinned(on, chat_id.to_owned(), true, cx),
            ActivityShelf::Active => self.set_chat_pinned(on, chat_id.to_owned(), false, cx),
            ActivityShelf::Working | ActivityShelf::Snoozed => return,
        }
        if quiet && let Some(target) = target {
            self.reopen_attention(on, target, cx);
        }
    }

    pub(super) fn render_activity_entry(
        &mut self,
        on: &RowComputer,
        entry: &ActivityEntry,
        slots: &std::collections::HashMap<RowId, usize>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let now = Utc::now();
        // Only the window's chat in front reads as selected.
        let selected = self.front_thread_on(on, cx);
        let jump_hints = self.jump_hints && !self.overlay_owns_keyboard(cx);
        let profile_key = self.active_sidebar_pin_profile_key(on, cx);
        let filter = self.settings.space_filter.clone();
        let visible_pins = std::sync::Arc::new(self.active_sidebar_pins(on, cx));
        let compact = matches!(entry.shelf, ActivityShelf::Snoozed | ActivityShelf::Settled);
        // Show jump hints for the first JUMP_SLOTS rows when hints are enabled.
        let jump_label: Option<SharedString> = jump_hints
            .then(|| slots.get(&entry.id).copied())
            .flatten()
            .filter(|slot| *slot < JUMP_SLOTS)
            .and_then(|slot| {
                let combo = self.settings.keymap.get(ShortcutId::JumpSession(slot));
                (!combo.is_empty()).then(|| badge_combo(combo).into())
            });
        let chat = match &entry.source {
            ActivitySource::Chat(chat) => chat,
            ActivitySource::Cloud(row) => {
                let element = self
                    .render_cloud_sidebar_row(
                        row,
                        entry.status,
                        jump_label,
                        Some(compact),
                        theme,
                        cx,
                    )
                    .map(|(_, _, row)| row);
                let id = entry.id.key();
                let key = entry.shelf.key();
                return div()
                    .id(SharedString::from(format!("activity-entry-{id}")))
                    .aria_label(SharedString::from(format!(
                        "{} {}",
                        row.title.as_deref().unwrap_or("New session"),
                        crate::state::attention_label(entry.attention, now)
                    )))
                    .debug_selector(move || format!("activity-row-{key}-{id}"))
                    .children(element)
                    .into_any_element();
            }
        };
        let data = {
            let state = on.source.read(cx);
            self.sidebar_chat_data(on, entry.status, chat.clone(), state)
        };
        let drag = profile_key.clone().map(|profile_key| SidebarSessionDrag {
            computer: on.key.clone(),
            chat_id: chat.id.clone(),
            visible_ids: visible_pins.clone(),
            filter: filter.clone(),
            profile_key,
        });
        let harness = self
            .settings
            .sidebar_show_harness
            .then(|| chat.config.as_ref().map(crate::pickers::chat_provider))
            .flatten();
        let background = on.source.read(cx).background_work_for(&chat.id, now);
        let attention = entry.attention;
        let full_label = match attention {
            AttentionState::Snoozed { until } => format!(
                "Snoozed until {}",
                until.with_timezone(&chrono::Local).to_rfc3339()
            ),
            _ => crate::state::attention_label(attention, now),
        };
        let time_label = if let AttentionState::Snoozed { until } = attention {
            until
                .with_timezone(&chrono::Local)
                .format("%b %-d, %-I:%M %p")
                .to_string()
        } else {
            format_time_ago(chat.last_message_at.unwrap_or(chat.created_at), now)
        };
        let row = self.render_chat_row(
            on,
            chat.id.clone(),
            transcript::single_line(&chat.title.clone().unwrap_or_else(|| "New session".into()))
                .into(),
            time_label.into(),
            data.folder.into(),
            data.branch.map(SharedString::from),
            data.change_request,
            harness,
            entry.status,
            background,
            selected.as_deref() == Some(chat.id.as_str()),
            false,
            false,
            drag,
            jump_label,
            self.settings.sidebar_show_project_icon,
            false,
            None,
            Some(compact),
            None,
            theme,
            cx,
        );
        let row_group_id = entry.group_id.clone();
        let row_shelf = entry.shelf;
        let row_chat_id = chat.id.clone();
        div()
            .id(SharedString::from(format!("activity-entry-{}", chat.id)))
            .aria_label(SharedString::from(format!(
                "{} {}",
                chat.title.as_deref().unwrap_or("New session"),
                full_label
            )))
            .debug_selector({
                let id = chat.id.clone();
                let key = entry.shelf.key();
                move || format!("activity-row-{key}-{id}")
            })
            .when_some(row_group_id, |el, gid| {
                el.on_drop::<SidebarSessionDrag>(cx.listener(
                    move |this, payload: &SidebarSessionDrag, _, cx| {
                        cx.stop_propagation();
                        this.drop_payload_on_thread_group(
                            payload,
                            row_shelf,
                            &gid,
                            Some(row_chat_id.clone()),
                            cx,
                        );
                    },
                ))
            })
            .child(row)
            .into_any_element()
    }

    /// The Activity list as keyed sidebar rows: one element per shelf
    /// (heading plus body), with a spacer that rests the lower shelves at the
    /// bottom when the list is short.
    pub(super) fn render_activity_rows(
        &mut self,
        on: &RowComputer,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> SidebarSessionRows {
        if let Some(front) = self.front_thread_on(on, cx) {
            self.maybe_assign_pending_thread_group(on, &front, cx);
        }
        let entries = self.activity_entries(on, cx);
        self.schedule_activity_wake(on, cx);
        let order = self.activity_order(on, &entries, cx);
        let slots = on
            .slots
            .clone()
            .unwrap_or_else(|| sidebar_model::jump_slots(&order));
        let visible: std::collections::HashSet<_> = order.iter().collect();
        let rows = entries
            .into_iter()
            .map(|entry| {
                if !visible.contains(&entry.id) {
                    return (entry, false, Empty.into_any_element());
                }
                let row = self.render_activity_entry(on, &entry, &slots, theme, cx);
                (entry, true, row)
            })
            .collect();
        self.render_activity_shelves(on, rows, theme, cx)
    }

    pub(super) fn render_activity_shelves(
        &mut self,
        on: &RowComputer,
        mut entries: Vec<(ActivityEntry, bool, AnyElement)>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> SidebarSessionRows {
        let groups_by_id: std::collections::HashMap<String, zuse_protocol::ThreadGroup> = self
            .active_thread_groups(on, cx)
            .into_iter()
            .map(|g| (g.id.clone(), g))
            .collect();
        let mut rendered: Vec<SidebarKeyedRow> = Vec::new();
        let mut lower: Vec<SidebarKeyedRow> = Vec::new();
        let mut previous_open = false;
        for shelf in ActivityShelf::ALL {
            let member_count = entries
                .iter()
                .filter(|(entry, _, _)| entry.shelf == shelf)
                .count();
            let dragging = self.sidebar_session_transfer.is_some();
            if member_count == 0
                && (matches!(shelf, ActivityShelf::Working | ActivityShelf::Snoozed)
                    || (shelf == ActivityShelf::Pinned && !dragging))
            {
                continue;
            }
            let show_header = shelf != ActivityShelf::Pinned || dragging;
            let collapsed = self.shelf_collapsed(shelf);
            let compact = matches!(shelf, ActivityShelf::Snoozed | ActivityShelf::Settled);
            let row_height = sidebar_row_height(compact, true, false);
            let mut shelf_entries = Vec::new();
            let mut remaining = Vec::new();
            for item in entries {
                if item.0.shelf == shelf {
                    shelf_entries.push(item);
                } else {
                    remaining.push(item);
                }
            }
            entries = remaining;

            let mut body: Vec<AnyElement> = Vec::new();
            let mut body_items_height = 0.0f32;
            let mut body_item_count = 0usize;
            if !collapsed {
                let mut idx = 0;
                while idx < shelf_entries.len() {
                    if let Some(gid) = shelf_entries[idx].0.group_id.clone()
                        && let Some(group) = groups_by_id.get(&gid).cloned()
                    {
                        let start = idx;
                        while idx < shelf_entries.len()
                            && shelf_entries[idx].0.group_id.as_deref() == Some(gid.as_str())
                        {
                            idx += 1;
                        }
                        let group_collapsed = self.thread_group_collapsed(shelf, &gid);
                        let group_count = idx - start;
                        let collapsed_status = collapsed_group_indicator(
                            shelf_entries[start..idx].iter().map(|(e, _, _)| e.status),
                        );
                        let header = self.render_thread_group_header(
                            on,
                            shelf,
                            &group,
                            group_count,
                            collapsed_status,
                            group_collapsed,
                            theme,
                            cx,
                        );
                        let accent = thread_groups::thread_group_accent(group.color.as_deref());
                        let mut member_rows: Vec<AnyElement> = Vec::new();
                        for (_, visible, row) in shelf_entries[start..idx].iter_mut() {
                            if *visible {
                                member_rows.push(std::mem::replace(row, Empty.into_any_element()));
                            }
                        }
                        let row_count = member_rows.len();
                        let elbow_h = if compact { 15.0 } else { 18.0 };
                        let wire_color = theme.text.opacity(0.16);
                        let wired_rows: Vec<AnyElement> = member_rows
                            .into_iter()
                            .enumerate()
                            .map(|(r_idx, row)| {
                                let last = r_idx + 1 == row_count;
                                div()
                                    .relative()
                                    .w_full()
                                    .pl(px(20.0))
                                    .child(
                                        div()
                                            .absolute()
                                            .left(px(11.5))
                                            .top(px(-1.0))
                                            .bottom_0()
                                            .w(px(9.0))
                                            .when(!last, |el| {
                                                el.child(
                                                    div()
                                                        .absolute()
                                                        .left_0()
                                                        .top_0()
                                                        .bottom_0()
                                                        .w(px(1.0))
                                                        .bg(wire_color),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .absolute()
                                                    .left_0()
                                                    .top_0()
                                                    .h(px(elbow_h))
                                                    .w_full()
                                                    .border_l_1()
                                                    .border_b_1()
                                                    .rounded_bl(px(5.0))
                                                    .border_color(wire_color),
                                            ),
                                    )
                                    .child(row)
                                    .into_any_element()
                            })
                            .collect();
                        let block_height = thread_groups::THREAD_GROUP_HEADER_HEIGHT
                            + row_height * row_count as f32;
                        let block = div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .when_some(accent, |el, c| {
                                el.rounded(px(7.0)).bg(c.opacity(0.07))
                            })
                            .child(header)
                            .when(!wired_rows.is_empty(), |el| {
                                el.child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .flex_col()
                                        .children(wired_rows),
                                )
                            })
                            .into_any_element();
                        body.push(block);
                        body_items_height += block_height;
                        body_item_count += 1;
                    } else {
                        let (_, visible, row) = &mut shelf_entries[idx];
                        if *visible {
                            body.push(std::mem::replace(row, Empty.into_any_element()));
                            body_items_height += row_height;
                            body_item_count += 1;
                        }
                        idx += 1;
                    }
                }
            } else {
                // Even in a collapsed shelf, the open thread stays visible.
                for (_, visible, row) in &mut shelf_entries {
                    if *visible {
                        body.push(std::mem::replace(row, Empty.into_any_element()));
                        body_items_height += row_height;
                        body_item_count += 1;
                    }
                }
            }

            if body.is_empty() && !collapsed {
                body.push(
                    div()
                        .h(px(ACTIVITY_EMPTY_HEIGHT))
                        .px(px(Theme::SPACE_SM))
                        .flex()
                        .items_center()
                        .text_size(crate::typography::text_xs())
                        .text_color(theme.text_muted.opacity(0.6))
                        .child(shelf.empty_text())
                        .into_any_element(),
                );
            }
            let more = shelf == ActivityShelf::Settled
                && !collapsed
                && member_count > self.activity_settled_limit;
            if more {
                body.push(
                    div()
                        .id("activity-settled-more")
                        .debug_selector(|| "activity-settled-more".into())
                        .role(gpui::Role::Button)
                        .tab_index(0)
                        .h(px(28.0))
                        .px(px(Theme::SPACE_SM))
                        .text_size(crate::typography::text_xs())
                        .text_color(theme.text_muted)
                        .cursor_pointer()
                        .child("Show more")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.activity_settled_limit += 25;
                            cx.notify();
                        }))
                        .into_any_element(),
                );
            }
            let body_rows = body.len();
            let body_height = if body_rows == 0 {
                0.0
            } else if member_count == 0 {
                ACTIVITY_EMPTY_HEIGHT
            } else {
                spaces::SIDEBAR_DISCLOSURE_BODY_INSET
                    + body_items_height
                    + if more { 28.0 } else { 0.0 }
                    + SIDEBAR_LIST_GAP * (body_item_count + usize::from(more)).saturating_sub(1) as f32
            };
            // Folded headers sit on one even rhythm (the first one included,
            // under the Activity heading); only a shelf that follows an open
            // body keeps a section gap to separate it from those rows.
            let gap = if previous_open {
                12.0
            } else {
                ACTIVITY_QUIET_GAP
            };
            previous_open = body_rows > 0;
            let collapsible = shelf != ActivityShelf::Pinned;
            let chevron = if collapsible {
                self.sidebar_disclosure_chevron(
                    &format!("shelf:{}", shelf.key()),
                    !collapsed,
                    theme,
                )
            } else {
                div().into_any_element()
            };
            let header = spaces::sidebar_disclosure_header(
                theme,
                None,
                shelf.label().into(),
                Some(member_count),
                None,
                chevron,
            )
            .id(SharedString::from(format!(
                "activity-shelf-{}",
                shelf.key()
            )))
            .debug_selector(move || format!("activity-shelf-{}", shelf.key()))
            .role(if collapsible {
                gpui::Role::Button
            } else {
                gpui::Role::Heading
            })
            .aria_expanded(!collapsed)
            .aria_label(SharedString::from(format!(
                "{}, {} {}",
                shelf.label(),
                member_count,
                if member_count == 1 {
                    "thread"
                } else {
                    "threads"
                }
            )))
            .when(collapsible, |el| {
                el.tab_index(0)
                    .on_key_down(cx.listener(move |this, event: &gpui::KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space")
                            && !event.is_held
                        {
                            this.toggle_activity_shelf(shelf, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_activity_shelf(shelf, cx);
                    }))
            });
            let first = rendered.is_empty() && lower.is_empty();
            let scroll = self.sidebar_scroll.clone();
            let shell = cx.weak_entity();
            let probe = gpui::canvas(
                move |bounds, window, cx| {
                    let inset = f32::from(bounds.top() - scroll.bounds().top() - scroll.offset().y)
                        .max(0.0);
                    window.defer(cx, move |_, cx| {
                        let _ = shell.update(cx, |shell, cx| {
                            if (shell.activity_list_inset - inset).abs() > 0.5 {
                                shell.activity_list_inset = inset;
                                cx.notify();
                            }
                        });
                    });
                },
                |_, _, _, _| {},
            )
            .w_full()
            .h_0();
            let element = div()
                .id(SharedString::from(format!("activity-{}", shelf.key())))
                .w_full()
                .flex()
                .flex_col()
                .pt(px(gap))
                .when(first, |el| el.child(probe))
                .when(show_header, |el| el.child(header))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .when(body_rows > 0 && member_count > 0, |el| {
                            el.pt(px(spaces::SIDEBAR_DISCLOSURE_BODY_INSET))
                        })
                        .gap(px(SIDEBAR_LIST_GAP))
                        .children(body),
                )
                // Every shelf answers a drop, so none falls through to the
                // Standard list's unpin; those without a meaning ignore it.
                .on_drop::<SidebarSessionDrag>(cx.listener(
                    move |this, payload: &SidebarSessionDrag, _, cx| {
                        cx.stop_propagation();
                        this.drop_payload_on_activity_shelf(payload, shelf, cx);
                    },
                ))
                .on_drop::<thread_groups::SidebarGroupDrag>(cx.listener(
                    move |this, payload: &thread_groups::SidebarGroupDrag, _, cx| {
                        cx.stop_propagation();
                        this.drop_group_on_activity_shelf(payload, shelf, cx);
                    },
                ))
                .into_any_element();
            let height =
                gap + if show_header {
                    spaces::SIDEBAR_DISCLOSURE_HEADER_HEIGHT
                } else {
                    0.0
                } + body_height;
            let keyed = (format!("shelf:{}", shelf.key()), height, element);
            if shelf.quiet() {
                lower.push(keyed);
            } else {
                rendered.push(keyed);
            }
        }
        // Rest the lower shelves at the bottom when there is room; a long
        // list scrolls naturally.
        let used: f32 = rendered
            .iter()
            .chain(lower.iter())
            .map(|(_, height, _)| *height)
            .sum::<f32>()
            + SIDEBAR_LIST_GAP * (rendered.len() + lower.len()) as f32
            + Theme::SPACE_SM;
        let viewport = f32::from(self.sidebar_scroll.bounds().size.height);
        // With Active folded away there is nothing to rest the lower shelves
        // under: they follow it directly instead of leaving an empty gap.
        let fill = if self.shelf_collapsed(ActivityShelf::Active) {
            0.0
        } else {
            (viewport - self.activity_list_inset - used - 8.0).max(0.0)
        };
        if fill > 0.0 {
            rendered.push((
                "activity-spacer".into(),
                fill,
                div().flex_none().h(px(fill)).into_any_element(),
            ));
        }
        rendered.extend(lower);
        SidebarSessionRows {
            projects: Default::default(),
            custom_count: 0,
            rows: rendered,
            pinned_count: 0,
            moving_row: None,
            model: Default::default(),
        }
    }
}

/// The one-line note under an empty, open shelf.
const ACTIVITY_EMPTY_HEIGHT: f32 = 22.0;
/// Space between consecutive quiet shelves (Working, Snoozed, Settled).
const ACTIVITY_QUIET_GAP: f32 = 4.0;

/// Cluster grouped entries adjacently within each shelf.
/// - Within a group, members keep their `session_ids` order (`member_index`).
/// - In Active, groups list above ungrouped threads (in order of each group's
///   highest-ranked member).
/// - In Pinned, Snoozed and Settled, each group takes its highest-ranked
///   member's position.
fn cluster_grouped_entries(
    entries: Vec<ActivityEntry>,
    group_of: &std::collections::HashMap<String, (String, usize)>,
) -> Vec<ActivityEntry> {
    if group_of.is_empty() {
        return entries;
    }
    let mut by_shelf: [Vec<ActivityEntry>; 5] = Default::default();
    for entry in entries {
        let idx = match entry.shelf {
            ActivityShelf::Pinned => 0,
            ActivityShelf::Active => 1,
            ActivityShelf::Working => 2,
            ActivityShelf::Snoozed => 3,
            ActivityShelf::Settled => 4,
        };
        by_shelf[idx].push(entry);
    }
    let mut out = Vec::new();
    for (shelf_idx, shelf_entries) in by_shelf.into_iter().enumerate() {
        let groups_first = shelf_idx == 1; // Active
        let mut group_order: Vec<String> = Vec::new();
        let mut grouped: std::collections::HashMap<String, Vec<ActivityEntry>> =
            std::collections::HashMap::new();
        let mut ungrouped: Vec<ActivityEntry> = Vec::new();
        let mut slots: Vec<Option<String>> = Vec::new();
        for entry in shelf_entries {
            if let Some(gid) = entry.group_id.clone() {
                if !grouped.contains_key(&gid) {
                    group_order.push(gid.clone());
                    slots.push(Some(gid.clone()));
                }
                grouped.entry(gid).or_default().push(entry);
            } else {
                slots.push(None);
                ungrouped.push(entry);
            }
        }
        for members in grouped.values_mut() {
            members.sort_by_key(|e| {
                group_of
                    .get(&e.id.key())
                    .map(|(_, pos)| *pos)
                    .unwrap_or(usize::MAX)
            });
        }
        if groups_first {
            for gid in group_order {
                if let Some(members) = grouped.remove(&gid) {
                    out.extend(members);
                }
            }
            out.extend(ungrouped);
        } else {
            let mut ungrouped_iter = ungrouped.into_iter();
            for slot in slots {
                match slot {
                    Some(gid) => {
                        if let Some(members) = grouped.remove(&gid) {
                            out.extend(members);
                        }
                    }
                    None => {
                        if let Some(entry) = ungrouped_iter.next() {
                            out.push(entry);
                        }
                    }
                }
            }
        }
    }
    out
}
