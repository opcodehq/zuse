//! The agent's checklist, docked above the composer.
//!
//! Every harness that plans (Claude's TodoWrite, OpenCode, ACP and Codex
//! plans) emits the *whole* list on each update, so the panel simply tracks the
//! latest `Todo` tool part of the selected chat. It is one row of the
//! composer's attached tray (`composer/tray.rs`), above the message queue.
//!
//! The first half of this file is pure — which list is current, what the header
//! says, which rows a long list folds to — so it is unit-tested without a
//! window. The second half is the gpui rendering on [`Composer`].

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::ops::Range;

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled, Window, div, prelude::*, px,
};

use zuse_doc::{MessagePart, MessageRole, SessionMessageEntry};
use zuse_protocol::{TodoItem, TodoStatus, ToolCall};
use zuse_viewport::privacy::SensitiveText;

use crate::composer::Composer;
use crate::composer::tray::{TrayPill, TrayTone};
use crate::icons::{self, icon};
use crate::motion::{self, AnimationExt as _};
use crate::theme::Theme;

/// Lists longer than this fold to a [`FOCUS_WINDOW`] around the current item.
pub(crate) const FOLD_ABOVE: usize = 6;
pub(crate) const FOCUS_WINDOW: usize = 3;

/// The checklist the agent most recently wrote, or `None` when there is none
/// (or the latest write cleared it with an empty list).
///
/// `entries` is the selected chat's own transcript; subagent traffic lives in
/// separate docs and never reaches it. ACP plans reuse one tool id for every
/// update, so "latest part" — not "first part with this id" — is the contract.
pub(crate) fn latest_todo(entries: &[SessionMessageEntry]) -> Option<Vec<TodoItem>> {
    let items = entries
        .iter()
        .rev()
        .filter(|entry| entry.role == MessageRole::Assistant)
        .flat_map(|entry| entry.parts.iter().rev())
        .find_map(|part| match part {
            MessagePart::Tool {
                call: ToolCall::Todo { items },
                ..
            } => Some(items),
            _ => None,
        })?;
    (!items.is_empty()).then(|| items.clone())
}

/// What the collapsed header reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TodoSummary {
    pub total: usize,
    pub done: usize,
    /// First in-progress item.
    pub active: Option<usize>,
    /// First item not yet completed.
    pub next: Option<usize>,
}

impl TodoSummary {
    pub fn of(items: &[TodoItem]) -> Self {
        let mut summary = Self {
            total: items.len(),
            done: 0,
            active: None,
            next: None,
        };
        for (ix, item) in items.iter().enumerate() {
            match item.status() {
                TodoStatus::Completed => summary.done += 1,
                TodoStatus::InProgress => {
                    summary.active.get_or_insert(ix);
                    summary.next.get_or_insert(ix);
                }
                TodoStatus::Pending => {
                    summary.next.get_or_insert(ix);
                }
            }
        }
        summary
    }

    pub fn finished(&self) -> bool {
        self.total > 0 && self.done == self.total
    }

    /// The item the header names: what is being worked on, else what is next.
    pub fn headline(&self) -> Option<usize> {
        self.active.or(self.next)
    }
}

/// The slice of a long list that stays visible when folded: three items with
/// the current one in the middle (one of context before it, one after),
/// clamped to the list ends. A finished list shows its last three. Lists up to
/// [`FOLD_ABOVE`] are never folded.
pub(crate) fn focus_window(items: &[TodoItem]) -> Range<usize> {
    let total = items.len();
    if total <= FOLD_ABOVE {
        return 0..total;
    }
    let summary = TodoSummary::of(items);
    let focus = summary.headline().unwrap_or(total - 1);
    let start = focus.saturating_sub(1).min(total - FOCUS_WINDOW);
    start..start + FOCUS_WINDOW
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FoldSide {
    Earlier,
    Later,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TodoRow {
    /// An item, by its index in the agent's list.
    Item(usize),
    /// A fold toggle standing in for `count` hidden items (`open`: they are
    /// currently revealed, and the row hides them again).
    Fold {
        side: FoldSide,
        count: usize,
        open: bool,
    },
}

/// The rows of the expanded list, top to bottom. Items always keep the
/// agent's order; folds sit at the edges of the list they stand for.
pub(crate) fn rows(items: &[TodoItem], show_earlier: bool, show_later: bool) -> Vec<TodoRow> {
    let window = focus_window(items);
    let earlier = window.start;
    let later = items.len() - window.end;
    let mut out = Vec::with_capacity(items.len() + 2);
    if earlier > 0 {
        out.push(TodoRow::Fold {
            side: FoldSide::Earlier,
            count: earlier,
            open: show_earlier,
        });
        if show_earlier {
            out.extend((0..earlier).map(TodoRow::Item));
        }
    }
    out.extend(window.clone().map(TodoRow::Item));
    if later > 0 {
        if show_later {
            out.extend((window.end..items.len()).map(TodoRow::Item));
        }
        out.push(TodoRow::Fold {
            side: FoldSide::Later,
            count: later,
            open: show_later,
        });
    }
    out
}

/// Identity of a finished list, so a dismissal holds until the agent writes a
/// different one.
fn signature(items: &[TodoItem]) -> u64 {
    let mut hasher = DefaultHasher::new();
    for item in items {
        item.text.hash(&mut hasher);
        item.status().hash(&mut hasher);
    }
    hasher.finish()
}

/// Per-chat presentation state. In memory only — like the right-pane flags in
/// `shell::SessionPanels` it lasts for the app run, not across restarts.
#[derive(Debug, Default, Clone)]
pub(crate) struct TodoPanelState {
    /// The user's explicit choice; `None` follows the automatic rule: open
    /// while work remains, compact once everything is done.
    expanded: Option<bool>,
    show_earlier: bool,
    show_later: bool,
    /// Signature of the list the user dismissed.
    dismissed: Option<u64>,
    /// Whether the previous frame was settled, to detect the transition.
    was_settled: bool,
    /// Bumped on every toggle so the list's fade-in replays.
    epoch: u32,
}

impl TodoPanelState {
    /// Feed the frame's facts in. `settled` is "everything done and the turn
    /// idle": reaching it drops any explicit choice, so the panel tidies itself
    /// to the compact state exactly once — a later manual expand is respected.
    pub fn observe(&mut self, settled: bool) {
        if settled && !self.was_settled {
            self.expanded = None;
        }
        self.was_settled = settled;
    }

    /// A finished list is compact by default even while a new turn runs, so
    /// last turn's checklist does not pop open again each time you send.
    pub fn is_expanded(&self, finished: bool) -> bool {
        self.expanded.unwrap_or(!finished)
    }

    pub fn toggle(&mut self, finished: bool) {
        self.expanded = Some(!self.is_expanded(finished));
        self.epoch = self.epoch.wrapping_add(1);
    }

    pub fn toggle_fold(&mut self, side: FoldSide) {
        match side {
            FoldSide::Earlier => self.show_earlier = !self.show_earlier,
            FoldSide::Later => self.show_later = !self.show_later,
        }
    }

    pub fn dismiss(&mut self, items: &[TodoItem]) {
        self.dismissed = Some(signature(items));
    }

    /// A dismissal holds until the agent writes a different list. It covers
    /// unfinished lists too: one the agent abandoned (an interrupted turn, a
    /// cancelled item that never completes) must not stay pinned forever.
    pub fn is_dismissed(&self, items: &[TodoItem]) -> bool {
        self.dismissed == Some(signature(items))
    }
}

/// The latest list for the selected chat, recomputed only when its transcript
/// changes (the scan walks back from the end, but a chat with no todo walks all
/// of it, and the composer renders far more often than the transcript changes).
#[derive(Debug, Default)]
pub(crate) struct TodoCache {
    key: Option<(String, u64, usize)>,
    items: Option<Vec<TodoItem>>,
}

impl TodoCache {
    pub fn latest(
        &mut self,
        chat: &str,
        revision: u64,
        entries: &[SessionMessageEntry],
    ) -> Option<&[TodoItem]> {
        let key = (chat.to_owned(), revision, entries.len());
        if self.key.as_ref() != Some(&key) {
            self.items = latest_todo(entries);
            self.key = Some(key);
        }
        self.items.as_deref()
    }
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

const ROW_PAD_X: f32 = 12.0;
const TEXT_SIZE: f32 = 13.0;
const TEXT_LINE: f32 = 18.0;
const GLYPH_SLOT: f32 = 14.0;

impl Composer {
    /// Expand or collapse the selected chat's task checklist, as a click on
    /// its tray row would. Returns whether the chat has a visible list.
    pub(crate) fn toggle_task_list(&mut self, cx: &mut Context<Self>) -> bool {
        let (chat_id, items) = {
            let state = self.state.read(cx);
            let Some(chat_id) = state.selected_chat.clone() else {
                return false;
            };
            let Some(items) =
                self.todo_cache
                    .latest(&chat_id, state.transcript_revision, &state.transcript)
            else {
                return false;
            };
            (chat_id, items.to_vec())
        };
        let panel = self.todo_panels.entry(chat_id).or_default();
        if panel.is_dismissed(&items) {
            return false;
        }
        panel.toggle(TodoSummary::of(&items).finished());
        cx.notify();
        true
    }

    /// The project plan row (`ProjectPlanTray`): a lime-washed pill naming
    /// the current item with "N of M done"; the chevron opens the timeline.
    pub(crate) fn todo_tray_pill(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<TrayPill> {
        let live = self.run_live(cx);
        let (chat_id, items) = {
            let state = self.state.read(cx);
            let chat_id = state.selected_chat.clone()?;
            let items = self
                .todo_cache
                .latest(&chat_id, state.transcript_revision, &state.transcript)?
                .to_vec();
            (chat_id, items)
        };
        let summary = TodoSummary::of(&items);
        let settled = summary.finished() && !live;

        let panel = self.todo_panels.entry(chat_id.clone()).or_default();
        panel.observe(settled);
        if panel.is_dismissed(&items) {
            return None;
        }
        let expanded = panel.is_expanded(summary.finished());
        let (show_earlier, show_later, epoch) = (panel.show_earlier, panel.show_later, panel.epoch);

        let theme = Theme::of(cx).clone();
        let view = cx.entity_id();
        let headline = summary.headline();
        let title: SharedString = match headline {
            Some(ix) => items[ix].text.clone().into(),
            None => "Project plan".into(),
        };
        let leading = match headline {
            Some(ix) => status_glyph(ix, items[ix].status(), live, &theme, view, cx),
            None => icon(icons::CHECKLIST)
                .size(px(14.0))
                .text_color(theme.accent)
                .into_any_element(),
        };
        let label = if expanded {
            "Collapse plan"
        } else {
            "Expand plan"
        };
        let finished = summary.finished();
        let weak = cx.weak_entity();
        let toggle_chat = chat_id.clone();
        let mut pill = TrayPill::new("todo-panel-toggle", title)
            .tone(TrayTone::Accent)
            .icon_element(leading)
            .subtitle(format!("{} of {} done", summary.done, summary.total))
            .fill(theme.accent.opacity(0.10), theme.accent.opacity(0.15))
            .on_click(label, move |_, _, cx| {
                weak.update(cx, |this, cx| {
                    this.todo_panels
                        .entry(toggle_chat.clone())
                        .or_default()
                        .toggle(finished);
                    cx.notify();
                })
                .ok();
            })
            .action(
                icon(if expanded {
                    icons::ALT_ARROW_UP
                } else {
                    icons::ALT_ARROW_DOWN
                })
                .size(px(16.0))
                .text_color(theme.text_muted),
            );
        // Dismissable whenever the turn is idle, finished or not.
        if !live {
            let dismiss_chat = chat_id.clone();
            let dismiss_items = items.clone();
            pill = pill.action(
                crate::composer::tray::tray_icon_action(
                    "todo-panel-dismiss",
                    icons::CLOSE,
                    "Dismiss plan",
                    crate::composer::tray::ICON_ACTION,
                    &theme,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.todo_panels
                        .entry(dismiss_chat.clone())
                        .or_default()
                        .dismiss(&dismiss_items);
                    cx.notify();
                })),
            );
        }
        if !expanded {
            return Some(pill);
        }
        let rows = rows(&items, show_earlier, show_later);
        let last = rows.len().saturating_sub(1);
        let list = div()
            .flex()
            .flex_col()
            .children(rows.into_iter().enumerate().map(|(row_ix, row)| match row {
                TodoRow::Item(ix) => {
                    todo_item_row(ix, &items[ix], row_ix < last, live, &theme, view, cx)
                }
                TodoRow::Fold { side, count, open } => {
                    self.todo_fold_row(&chat_id, side, count, open, &theme, cx)
                }
            }));
        // A long expanded fold scrolls instead of pushing the transcript up.
        let timeline = crate::edge_fade::edge_faded(
            Theme::TRANSCRIPT_FADE_BAND,
            true,
            true,
            div()
                .id("todo-panel-rows")
                .max_h((window.viewport_size().height * 0.3).min(px(256.0)))
                .overflow_y_scroll()
                .track_scroll(&self.todo_scroll)
                .px(px(ROW_PAD_X))
                .py(px(8.0))
                .child(list),
        )
        .fade_overflow_y(&self.todo_scroll);
        Some(
            pill.expanded(Some(
                div()
                    .child(timeline)
                    .with_animation(
                        SharedString::from(format!("todo-rows-{epoch}")),
                        motion::FADE_QUICK.animation(),
                        |el, t| el.opacity(t),
                    )
                    .into_any_element(),
            )),
        )
    }

    /// "N earlier" / "N later": stands in for the items folded off one end of a
    /// long list; clicking reveals them in place, clicking again hides them.
    fn todo_fold_row(
        &self,
        chat_id: &str,
        side: FoldSide,
        count: usize,
        open: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let accent = theme.accent;
        let noun = match side {
            FoldSide::Earlier => "earlier",
            FoldSide::Later => "later",
        };
        let text = SharedString::from(format!("{count} {noun}"));
        let aria = format!(
            "{} {count} {noun} items",
            if open { "Hide" } else { "Show" }
        );
        // The arrow points to where the hidden items are (or, once revealed,
        // back to where they fold away).
        let glyph = match (side, open) {
            (FoldSide::Earlier, false) | (FoldSide::Later, true) => icons::ALT_ARROW_UP,
            _ => icons::ALT_ARROW_DOWN,
        };
        let chat_id = chat_id.to_owned();
        div()
            .id(SharedString::from(format!("todo-fold-{noun}")))
            .role(gpui::Role::Button)
            .aria_label(aria)
            .h(px(24.0))
            .mb(px(4.0))
            .rounded(px(6.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .cursor_pointer()
            .hover(|s| s.bg(theme.element_hover))
            .tab_index(0)
            .focus_visible(move |s| s.bg(accent.opacity(0.14)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.todo_panels
                    .entry(chat_id.clone())
                    .or_default()
                    .toggle_fold(side);
                cx.notify();
            }))
            .child(
                div()
                    .w(px(GLYPH_SLOT))
                    .flex_none()
                    .flex()
                    .justify_center()
                    .child(icon(glyph).size(px(12.0)).text_color(theme.text_faint)),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.text_faint)
                    .child(text),
            )
            .into_any_element()
    }
}

/// One timeline row: the status glyph on a dashed connector to the next
/// item, then the text. Completed work recedes.
fn todo_item_row(
    ix: usize,
    item: &TodoItem,
    connector: bool,
    live: bool,
    theme: &Theme,
    view: gpui::EntityId,
    cx: &mut gpui::App,
) -> AnyElement {
    let status = item.status();
    let color = match status {
        TodoStatus::Completed => theme.text_muted,
        _ => theme.text,
    };
    div()
        .id(SharedString::from(format!("todo-item-{ix}")))
        .relative()
        .flex()
        .items_start()
        .gap(px(10.0))
        .pb(px(6.0))
        .when(connector, |el| {
            el.child(
                div()
                    .absolute()
                    .left(px(GLYPH_SLOT / 2.0 - 0.5))
                    .top(px(TEXT_LINE - 2.0))
                    .bottom(px(-2.0))
                    .w(px(1.0))
                    .border_l_1()
                    .border_dashed()
                    .border_color(theme.text_muted.opacity(0.35)),
            )
        })
        .child(
            div()
                .w(px(GLYPH_SLOT))
                .h(px(TEXT_LINE))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(status_glyph(ix, status, live, theme, view, cx)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(TEXT_SIZE))
                .line_height(px(TEXT_LINE))
                .text_color(color)
                .child(SensitiveText::new(item.text.clone())),
        )
        .into_any_element()
}

/// Lime tick / active / dashed pending circle. An in-progress item only
/// animates while the turn is live; on an idle chat it is a still ring, so a
/// stopped run does not look busy forever.
fn status_glyph(
    ix: usize,
    status: TodoStatus,
    live: bool,
    theme: &Theme,
    view: gpui::EntityId,
    cx: &mut gpui::App,
) -> AnyElement {
    match status {
        TodoStatus::Completed => icon(icons::CHECK)
            .size(px(14.0))
            .text_color(theme.accent)
            .into_any_element(),
        TodoStatus::InProgress if live => crate::loaders::mini_glyph_spinner(
            format!("todo-active-{ix}"),
            2.5,
            theme.loader_glyph(),
            view,
            cx,
        )
        .into_any_element(),
        TodoStatus::InProgress => div()
            .size(px(12.0))
            .rounded_full()
            .border_1()
            .border_color(theme.accent)
            .flex()
            .items_center()
            .justify_center()
            .child(div().size(px(4.0)).rounded_full().bg(theme.accent))
            .into_any_element(),
        TodoStatus::Pending => div()
            .size(px(12.0))
            .rounded_full()
            .border_1()
            .border_dashed()
            .border_color(theme.text_muted.opacity(0.5))
            .into_any_element(),
    }
}
