//! The optional Activity sidebar (`settings.sidebar_layout`): one unified
//! list instead of the Standard project/device tree. Pinned and Active are
//! cards on top; the Working, Snoozed and Settled shelves collapse below
//! (Snoozed and Settled as compact rows). Shelves and the Working exit grace
//! come from [`zuse_protocol::activity`], shared with the browser.
//!
//! Drops carry intent: Pinned pins (waking a quiet thread), Active unpins and
//! wakes, Settled settles. Working is automatic and Snoozed needs a time, so
//! they take no drops (the row menu snoozes).
use super::*;
use std::collections::HashSet;
use zuse_protocol::activity::{
    ActivityShelf, SidebarLayout, active_rank, activity_signals_on_hosts, shelf as shelf_for,
};
use zuse_protocol::{AttentionRequest, AttentionState, ChatIndicator};

/// One classified Activity entry.
pub(super) struct ActivityEntry {
    pub status: ChatIndicator,
    pub id: String,
    pub source: ActivitySource,
    pub project_key: Option<String>,
    pub shelf: ActivityShelf,
    /// The attention state `shelf` was chosen from; the row's label reads
    /// this same snapshot, so a deadline passing mid-render can't split them.
    pub attention: AttentionState,
    pub rank: i64,
}

pub(super) enum ActivitySource {
    Chat(zuse_protocol::Chat),
    Cloud(serde_json::Value),
}

impl ActivityEntry {
    pub(super) fn selected(&self, shell: &Shell, cx: &App) -> bool {
        match &self.source {
            ActivitySource::Chat(_) => shell
                .state
                .read(cx)
                .selected_chat_row()
                .is_some_and(|chat| chat.thread_id() == self.id),
            ActivitySource::Cloud(row) => shell.cloud_row_selected(row, cx),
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
        if let Some(owner) = self.sidebar_owner.clone() {
            cx.defer(move |cx| {
                let _ = owner.update(cx, |owner, cx| owner.toggle_activity_shelf(shelf, cx));
            });
            return;
        }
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
        if let Some(owner) = self.sidebar_owner.clone() {
            cx.defer(move |cx| {
                let _ = owner.update(cx, |owner, cx| owner.set_sidebar_layout(layout, cx));
            });
            return;
        }
        self.pull_settings(cx);
        if self.settings.sidebar_layout == layout {
            return;
        }
        self.cancel_sidebar_session_transfer(cx);
        self.settings.sidebar_layout = layout;
        self.sidebar_prev_order.clear();
        self.schedule_save(cx);
        self.sync_computer_sidebar_layout(cx);
        cx.notify();
    }

    /// Classify every entry into its shelf, in display order. Observing
    /// advances the local tracker (reset with the account scope).
    pub(super) fn activity_entries(&mut self, cx: &mut Context<Self>) -> Vec<ActivityEntry> {
        let filter = self.settings.space_filter.clone();
        self.activity_entries_for_filter(filter.as_deref(), cx)
    }

    pub(super) fn activity_entries_for_filter(
        &mut self,
        filter: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Vec<ActivityEntry> {
        let mut tracker = std::mem::take(&mut self.activity_tracker);
        if self.activity_generation != self.state.read(cx).runtime_generation {
            tracker.reset();
            self.activity_settled_limit = 10;
            self.activity_generation = self.state.read(cx).runtime_generation;
        }
        let entries = self.project_activity_entries(&mut tracker, filter, cx);
        self.activity_tracker = tracker;
        entries
    }

    fn project_activity_entries(
        &self,
        tracker: &mut zuse_protocol::activity::ActivityTracker,
        filter: Option<&str>,
        cx: &Context<Self>,
    ) -> Vec<ActivityEntry> {
        let now = Utc::now();
        let pins = self.active_sidebar_pins(cx);
        let selected_filter = filter.and_then(|id| self.sidebar_filter_space(id, cx));
        let local_filter = self.computer_project_filter(filter, cx);
        let state = self.state.read(cx);
        if self.activity_generation != state.runtime_generation {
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
        let cloud_ids: Vec<String> = cloud_rows
            .iter()
            .filter_map(|row| row["workspaceId"].as_str())
            .map(|id| format!("{CLOUD_ROW_PREFIX}{id}"))
            .collect();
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
                let shelf = shelf_for(
                    own,
                    pin.is_some(),
                    seen.working && self.settings.sidebar_show_working,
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
                    id: chat.id.clone(),
                    project_key: chat
                        .space_id
                        .as_deref()
                        .and_then(|id| state.space_row(id))
                        .map(super::remote_workspaces::shared_project_key),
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
            let workspace = row["workspaceId"].as_str().unwrap_or_default();
            let target = zuse_protocol::AttentionTarget::CloudWorkspace {
                workspace_id: workspace.to_owned(),
            };
            let own = state
                .attention_policy(&target)
                .map_or(AttentionState::Active, |policy| policy.state(now));
            let pin = pins.iter().position(|pin| pin == &id);
            let shelf = shelf_for(
                own,
                pin.is_some(),
                seen.working && self.settings.sidebar_show_working,
            );
            let at = row["updatedAt"]
                .as_i64()
                .or_else(|| row["createdAt"].as_i64())
                .and_then(chrono::DateTime::from_timestamp_millis)
                .unwrap_or(now);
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
                id,
                source: ActivitySource::Cloud(row),
                project_key,
                status,
                shelf,
                attention: own,
                rank,
            });
        }
        entries.sort_by(|a, b| {
            a.shelf
                .cmp(&b.shelf)
                .then(b.rank.cmp(&a.rank))
                .then_with(|| a.id.cmp(&b.id))
        });
        entries
    }

    pub(super) fn activity_visible_order(&self, cx: &Context<Self>) -> Vec<String> {
        let mut settled = 0;
        self.project_activity_entries(
            &mut self.activity_tracker.clone(),
            self.settings.space_filter.as_deref(),
            cx,
        )
        .into_iter()
        .filter(|entry| {
            if entry.shelf == ActivityShelf::Settled {
                settled += 1;
            }
            (entry.shelf != ActivityShelf::Active && entry.selected(self, cx))
                || (!self.shelf_collapsed(entry.shelf)
                    && (entry.shelf != ActivityShelf::Settled
                        || settled <= self.activity_settled_limit))
        })
        .map(|entry| entry.id)
        .collect()
    }

    pub(super) fn reveal_activity_chat(&mut self, chat_id: &str, cx: &mut Context<Self>) -> bool {
        let Some(entry) = self
            .activity_entries(cx)
            .into_iter()
            .find(|entry| entry.id == chat_id)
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
    pub(super) fn schedule_activity_wake(&mut self, cx: &mut Context<Self>) {
        let Some(at) = self.activity_tracker.next_wake(Utc::now()) else {
            self.activity_wake = None;
            return;
        };
        if self
            .activity_wake
            .as_ref()
            .is_some_and(|(due, _)| *due == at)
        {
            return;
        }
        let wait = (at - Utc::now()).to_std().unwrap_or_default() + Duration::from_millis(30);
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |shell, cx| {
                shell.activity_wake = None;
                cx.notify();
            })
            .ok();
        });
        self.activity_wake = Some((at, task));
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
        let remote_chat = self
            .computer_navigation
            .iter()
            .find(|target| target.chat == payload.chat_id)
            .map(|target| target.computer.as_str())
            .filter(|computer| *computer != "local");
        if remote_chat.is_some()
            || self.active_sidebar_pin_profile_key(cx).as_deref() != Some(&payload.profile_key)
        {
            let owner = self
                .remote_workspaces
                .iter()
                .find(|workspace| {
                    remote_chat.is_none_or(|key| workspace.key == key)
                        && workspace
                            .shell
                            .read(cx)
                            .active_sidebar_pin_profile_key(cx)
                            .as_deref()
                            == Some(&payload.profile_key)
                })
                .map(|workspace| workspace.shell.clone());
            if let Some(owner) = owner {
                owner.update(cx, |shell, cx| {
                    shell.drop_payload_on_activity_shelf(payload, shelf, cx)
                });
                return;
            }
        }
        let takes_drops = matches!(
            shelf,
            ActivityShelf::Pinned | ActivityShelf::Active | ActivityShelf::Settled
        );
        if takes_drops
            && self.active_sidebar_pin_profile_key(cx).as_deref() == Some(&payload.profile_key)
        {
            self.drop_on_activity_shelf(&payload.chat_id, shelf, cx);
        } else {
            self.cancel_sidebar_session_transfer(cx);
        }
    }

    pub(super) fn drop_on_activity_shelf(
        &mut self,
        chat_id: &str,
        shelf: ActivityShelf,
        cx: &mut Context<Self>,
    ) {
        self.cancel_sidebar_session_transfer(cx);
        let now = Utc::now();
        let target = self.attention_target_for_row(chat_id, cx);
        let state = self.state.read(cx);
        let quiet = target
            .as_ref()
            .and_then(|target| state.attention_policy(target))
            .is_some_and(|policy| policy.quiet(now))
            || state.attention_view().own_state(chat_id, now).quiet();
        match shelf {
            ActivityShelf::Settled => {
                if let Some(target) = target {
                    self.change_attention(target, AttentionRequest::Settled, cx);
                }
                return;
            }
            ActivityShelf::Pinned => self.set_chat_pinned(chat_id.to_owned(), true, cx),
            ActivityShelf::Active => self.set_chat_pinned(chat_id.to_owned(), false, cx),
            ActivityShelf::Working | ActivityShelf::Snoozed => return,
        }
        if quiet && let Some(target) = target {
            self.reopen_attention(target, cx);
        }
    }

    pub(super) fn render_activity_entry(
        &mut self,
        entry: &ActivityEntry,
        visible_order: &[String],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let now = Utc::now();
        let selected = self
            .state
            .read(cx)
            .selected_chat_row()
            .map(|chat| chat.thread_id().to_owned());
        let jump_hints = self.jump_hints && !self.overlay_owns_keyboard(cx);
        let profile_key = self.active_sidebar_pin_profile_key(cx);
        let filter = self.settings.space_filter.clone();
        let visible_pins = std::sync::Arc::new(self.active_sidebar_pins(cx));
        let compact = matches!(entry.shelf, ActivityShelf::Snoozed | ActivityShelf::Settled);
        let chat = match &entry.source {
            ActivitySource::Chat(chat) => chat,
            ActivitySource::Cloud(row) => {
                let jump_label = jump_hints
                    .then(|| {
                        self.computer_jump_slots
                            .as_ref()
                            .and_then(|slots| slots.get(&entry.id).copied())
                            .or_else(|| visible_order.iter().position(|id| id == &entry.id))
                    })
                    .flatten()
                    .filter(|slot| *slot < JUMP_SLOTS)
                    .and_then(|slot| {
                        let combo = self.settings.keymap.get(ShortcutId::JumpSession(slot));
                        (!combo.is_empty()).then(|| badge_combo(combo).into())
                    });
                let element = self
                    .render_cloud_sidebar_row_with_layout(
                        row,
                        jump_label,
                        Some(compact),
                        Some(entry.status),
                        theme,
                        cx,
                    )
                    .map(|(_, _, row)| row);
                let id = entry.id.clone();
                let key = entry.shelf.key();
                return div()
                    .id(SharedString::from(format!("activity-entry-{id}")))
                    .aria_label(SharedString::from(format!(
                        "{} {}",
                        row["title"].as_str().unwrap_or("New session"),
                        crate::state::attention_label(entry.attention, now)
                    )))
                    .debug_selector(move || format!("activity-row-{key}-{id}"))
                    .children(element)
                    .into_any_element();
            }
        };
        let data = {
            let state = self.state.read(cx);
            self.sidebar_chat_data(entry.status, chat.clone(), state)
        };
        let drag = profile_key.clone().map(|profile_key| SidebarSessionDrag {
            chat_id: chat.id.clone(),
            visible_ids: visible_pins.clone(),
            filter: filter.clone(),
            profile_key,
        });
        let harness = self
            .settings
            .sidebar_show_harness
            .then(|| chat.config.as_ref().map(|c| c.harness))
            .flatten();
        let background = self.state.read(cx).background_work_for(&chat.id, now);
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
        // Show jump hints for the first JUMP_SLOTS rows when hints are enabled.
        let jump_label = jump_hints
            .then(|| {
                self.computer_jump_slots
                    .as_ref()
                    .map(|slots| slots.get(&chat.id).copied())
                    .unwrap_or_else(|| {
                        visible_order
                            .iter()
                            .take(JUMP_SLOTS)
                            .position(|id| id == &chat.id)
                    })
            })
            .flatten()
            .and_then(|slot| {
                let combo = self.settings.keymap.get(ShortcutId::JumpSession(slot));
                (jump_hints && slot < JUMP_SLOTS && !combo.is_empty())
                    .then(|| badge_combo(combo).into())
            });
        let row = self.render_chat_row(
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
            theme,
            cx,
        );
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
            .child(row)
            .into_any_element()
    }

    /// The Activity list as keyed sidebar rows: one element per shelf
    /// (heading plus body), with a spacer that rests the lower shelves at the
    /// bottom when the list is short.
    pub(super) fn render_activity_rows(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> SidebarSessionRows {
        let entries = self.activity_entries(cx);
        self.schedule_activity_wake(cx);
        let mut settled = 0;
        let visible_order: Vec<String> = entries
            .iter()
            .filter(|entry| {
                if entry.shelf == ActivityShelf::Settled {
                    settled += 1;
                }
                (entry.shelf != ActivityShelf::Active && entry.selected(self, cx))
                    || (!self.shelf_collapsed(entry.shelf)
                        && (entry.shelf != ActivityShelf::Settled
                            || settled <= self.activity_settled_limit))
            })
            .map(|entry| entry.id.clone())
            .collect();
        let rows = entries
            .into_iter()
            .map(|entry| {
                let visible = visible_order.contains(&entry.id);
                let row = self.render_activity_entry(&entry, &visible_order, theme, cx);
                (entry, visible, row)
            })
            .collect();
        self.render_activity_shelves(rows, theme, cx)
    }

    pub(super) fn render_activity_shelves(
        &mut self,
        mut entries: Vec<(ActivityEntry, bool, AnyElement)>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> SidebarSessionRows {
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
            let mut shown = Vec::new();
            let mut remaining = Vec::new();
            for (entry, visible, row) in entries {
                if entry.shelf == shelf {
                    if visible {
                        shown.push(row);
                    }
                } else {
                    remaining.push((entry, visible, row));
                }
            }
            entries = remaining;
            let mut body = shown;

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
                    + row_height * (body_rows - usize::from(more)) as f32
                    + if more { 28.0 } else { 0.0 }
                    + SIDEBAR_LIST_GAP * body_rows.saturating_sub(1) as f32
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
        }
    }
}

/// The one-line note under an empty, open shelf.
const ACTIVITY_EMPTY_HEIGHT: f32 = 22.0;
/// Space between consecutive quiet shelves (Working, Snoozed, Settled).
const ACTIVITY_QUIET_GAP: f32 = 4.0;

#[cfg(test)]
mod tests {
    use zuse_protocol::activity::{ActivityShelf, SidebarLayout};

    #[test]
    fn standard_is_the_default_and_every_lower_shelf_starts_collapsed() {
        let settings = crate::settings::UiSettings::default();
        assert_eq!(settings.sidebar_layout, SidebarLayout::Standard);
        for shelf in [
            ActivityShelf::Working,
            ActivityShelf::Snoozed,
            ActivityShelf::Settled,
        ] {
            assert!(
                settings
                    .sidebar_collapsed_shelves
                    .iter()
                    .any(|key| key == shelf.key()),
                "{shelf:?}"
            );
        }
        // An older settings file without the fields reads as Standard.
        let old: crate::settings::UiSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.sidebar_layout, SidebarLayout::Standard);
    }
}
