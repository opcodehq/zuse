//! The find-in-chat bar: "n of m" over the transcript rows, Enter and
//! Shift+Enter to step, highlights painted by the markdown renderer.
use super::*;
use crate::chat_find::{self, FindMatch};
use crate::popover;
use gpui::{Focusable, KeyDownEvent};
use zuse_viewport::input::{Changed, ShiftSubmitted, Submitted, TextInput};

/// How far the bar reaches below the titlebar.
const FIND_BAR_CLEARANCE_PX: f32 = 36.0;
/// Space above the first row while the bar would cover a match in it.
const FIND_BAR_ROOM_PX: f32 = FIND_BAR_CLEARANCE_PX + 8.0;
/// Frames a match gets to be painted after moving to it.
const SETTLE_FRAMES: u8 = 4;

pub(super) struct FindBar {
    input: Entity<TextInput>,
    needle: Vec<char>,
    matches: Vec<FindMatch>,
    active: Option<usize>,
    /// Frames left to find where the active match was painted and move it into view.
    settle: u8,
    /// Where the bar was last painted.
    bounds: Rc<Cell<Bounds<Pixels>>>,
    /// The first row makes room for the bar: it cannot scroll out from under it.
    room: bool,
    /// The chat a search result opened the bar in. It closes with that chat.
    opened_in: Option<String>,
    /// Per-row match counts for `needle`, keyed by the row's content
    /// identity so streaming and remounts only rescan what changed.
    counts: HashMap<SharedString, (usize, usize)>,
    _subscriptions: [Subscription; 3],
}

/// A message to open at, from a search over every chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MessageTarget {
    pub chat_id: String,
    pub message_id: String,
    pub part_id: String,
    /// Text the message contains, marked there like any other match.
    pub find: String,
}

pub(super) struct Landing {
    target: MessageTarget,
    /// The window of history reaching back to the message was asked for.
    requested: bool,
}

impl FindBar {
    /// An identity for a row's searchable content; `None` for rows that
    /// show no prose of their own (tools, chips, cards).
    fn row_identity(row: &Row) -> Option<usize> {
        match &row.kind {
            RowKind::User { text, .. } => Some(text.as_ptr() as usize ^ text.len()),
            RowKind::Markdown { tree, block_ix } | RowKind::LiveMarkdown { tree, block_ix } => tree
                .blocks
                .get(*block_ix)
                .map(|top| Arc::as_ptr(top) as usize),
            _ => None,
        }
    }

    /// The text elements a row paints, in order.
    fn row_texts(row: &Row) -> Vec<String> {
        let mut texts = Vec::new();
        match &row.kind {
            RowKind::User { text, .. } => texts.push(text.to_string()),
            RowKind::Markdown { tree, block_ix } | RowKind::LiveMarkdown { tree, block_ix } => {
                if let Some(top) = tree.blocks.get(*block_ix) {
                    chat_find::block_texts(&top.block, &mut texts);
                }
            }
            _ => {}
        }
        texts
    }
}

impl Transcript {
    pub fn find_open(&self) -> bool {
        self.find.is_some()
    }

    /// Open the bar, or focus and select its query when it is already open.
    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(find) = &self.find {
            let input = find.input.clone();
            window.focus(&input.read(cx).focus_handle(cx), cx);
            window.dispatch_action(Box::new(gpui_base::input::SelectAll), cx);
            return;
        }
        self.install_find(window, cx);
        cx.notify();
    }

    fn install_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = tr(cx, msg::chat::find_in_chat_placeholder);
        let input = cx.new(|cx| TextInput::new(&placeholder, window, cx));
        let subscriptions = [
            cx.subscribe(&input, |this, _, _: &Changed, cx| {
                this.refresh_find(true, cx)
            }),
            cx.subscribe(&input, |this, _, _: &Submitted, cx| this.step_find(1, cx)),
            cx.subscribe(&input, |this, _, _: &ShiftSubmitted, cx| {
                this.step_find(-1, cx)
            }),
        ];
        input.update(cx, |input, cx| input.focus(cx));
        self.find = Some(FindBar {
            input,
            needle: Vec::new(),
            matches: Vec::new(),
            active: None,
            settle: 0,
            bounds: Rc::default(),
            room: false,
            opened_in: None,
            counts: HashMap::new(),
            _subscriptions: subscriptions,
        });
    }

    /// Open the bar on a search result's text, at its message. The chat may
    /// still be loading, or the message may be older than what is loaded:
    /// [`Self::land_on_target`] finishes the job once it is there.
    pub(crate) fn open_at_message(
        &mut self,
        target: MessageTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_find(window, cx);
        if let Some(find) = self.find.as_mut() {
            // Set beside the input, so its change event finds nothing new
            // and does not move to the first match on screen.
            find.needle = chat_find::normalize_query(&target.find);
            find.counts.clear();
            find.matches.clear();
            find.active = None;
            find.opened_in = Some(target.chat_id.clone());
            find.input.update(cx, |input, cx| {
                input.set_value(target.find.clone().into(), cx)
            });
        }
        self.landing = Some(Landing {
            target,
            requested: false,
        });
        cx.notify();
    }

    /// Put the keyboard in the open bar.
    pub(crate) fn focus_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(find) = &self.find {
            window.focus(&find.input.read(cx).focus_handle(cx), cx);
        }
    }

    /// Move to the search result's message once its rows exist.
    fn land_on_target(&mut self, cx: &mut Context<Self>) {
        let Some(landing) = &self.landing else {
            return;
        };
        let target = &landing.target;
        let rows = self.row_model.rows();
        if self.chat_id.as_deref() != Some(target.chat_id.as_str()) || rows.is_empty() {
            return;
        }
        let Some(row_ix) = rows
            .iter()
            .position(|row| row.entry_id.as_ref() == target.message_id)
        else {
            let history = self.state.read(cx).native_history_status(None);
            match history {
                // Older than the loaded window: ask for everything back to it.
                Some(false) if !landing.requested => {
                    let message = target.message_id.clone();
                    if let Some(landing) = self.landing.as_mut() {
                        landing.requested = true;
                    }
                    let state = self.state.clone();
                    cx.defer(move |cx| {
                        state.update(cx, |state, cx| state.load_native_back_to(message, cx));
                    });
                }
                Some(true) => {}
                // All of it is here, or the host ignored the request.
                _ => {
                    self.landing = None;
                    self.refresh_find(false, cx);
                }
            }
            return;
        };
        // A block's row is `{message}#{part}.{block}`.
        let part = format!("{}#{}.", target.message_id, target.part_id);
        let message = target.message_id.clone();
        // A closed fold has no rows for its text. Open it, and finish once
        // they are there.
        let work = format!("{message}#work");
        if !rows.iter().any(|row| row.id.starts_with(&part))
            && let Some(work) = rows.iter().find(|row| row.id.as_ref() == work)
            && self.fold(&work.id).open != Some(true)
        {
            let work = work.id.clone();
            let fold = self.folds.entry(work).or_default();
            fold.open = Some(true);
            fold.toggled_at = None;
            let transcript = cx.weak_entity();
            cx.defer(move |cx| {
                transcript
                    .update(cx, |this, cx| {
                        this.last_source = None;
                        this.sync(cx);
                        this.list.remeasure();
                        cx.notify();
                    })
                    .ok();
            });
            return;
        }
        self.landing = None;
        self.refresh_find(false, cx);
        let of = |ix: usize| self.row_model.rows().get(ix);
        let found = self.find.as_ref().and_then(|find| {
            let first = |wanted: &dyn Fn(&Row) -> bool| {
                find.matches
                    .iter()
                    .position(|found| of(found.row_ix).is_some_and(wanted))
            };
            first(&|row| row.id.starts_with(&part))
                .or_else(|| first(&|row| row.entry_id.as_ref() == message))
        });
        if let Some(find) = self.find.as_mut() {
            find.active = found;
        }
        if found.is_some() {
            self.reveal_find_match(cx);
        } else {
            // The text reads differently once rendered: the message itself
            // is still the place to open.
            self.begin_scroll_navigation();
            self.put_row_at_top(row_ix);
            Self::draw_again(cx);
        }
    }

    /// A search result and the bar it opened stay with their chat: leaving it,
    /// even before the message could be shown, closes both.
    pub(super) fn leave_search_result(&mut self, cx: &mut Context<Self>) {
        if (self.find.as_ref())
            .and_then(|find| find.opened_in.as_ref())
            .is_some_and(|chat| self.chat_id.as_ref() != Some(chat))
        {
            self.close_find(cx);
        } else if let Some(find) = &mut self.find {
            find.room = false;
        }
    }

    pub(super) fn find_bar_room(&self) -> f32 {
        if self.find.as_ref().is_some_and(|find| find.room) {
            FIND_BAR_ROOM_PX
        } else {
            0.0
        }
    }

    /// Open a clipped prompt that hides a match.
    fn unfold_row(&mut self, row_ix: usize) {
        let Some(row) = self.row_model.rows().get(row_ix) else {
            return;
        };
        if let RowKind::User { text, .. } = &row.kind
            && user_message_needs_collapse(text)
        {
            let fold = self.user_folds.entry(row.id.clone()).or_default();
            if fold.open != Some(true) {
                fold.open = Some(true);
                fold.toggled_at = None;
                self.list.remeasure();
            }
        }
    }

    pub fn close_find(&mut self, cx: &mut Context<Self>) {
        self.landing = None;
        if let Some(find) = self.find.take() {
            if find.room {
                self.list.remeasure_items(0..1);
            }
            chat_find::clear_highlight(cx.entity_id().as_u64());
            cx.emit(TranscriptEvent::FindClosed);
            cx.notify();
        }
    }

    /// Recompute the matches. A new query lands on the first match at or
    /// below what the reader is looking at; otherwise the active match
    /// follows its row as the chat changes.
    pub(super) fn refresh_find(&mut self, query_changed: bool, cx: &mut Context<Self>) {
        let top_row = self.list.logical_scroll_top().item_ix;
        let Some(find) = self.find.as_mut() else {
            return;
        };
        if query_changed {
            let needle = chat_find::normalize_query(&find.input.read(cx).value(cx));
            if needle == find.needle {
                return;
            }
            find.needle = needle;
            find.counts.clear();
            // The reader looks for something else now.
            self.landing = None;
        }
        let previous_index = find.active;
        let previous = previous_index.and_then(|ix| find.matches.get(ix)).cloned();
        let mut matches = Vec::new();
        let mut live = HashSet::new();
        if !find.needle.is_empty() {
            for (row_ix, row) in self.row_model.rows().iter().enumerate() {
                let Some(identity) = FindBar::row_identity(row) else {
                    continue;
                };
                live.insert(row.id.clone());
                let count = match find.counts.get(&row.id) {
                    Some((cached, count)) if *cached == identity => *count,
                    _ => {
                        let texts = FindBar::row_texts(row);
                        let count = chat_find::count_matches(&texts, &find.needle);
                        find.counts.insert(row.id.clone(), (identity, count));
                        count
                    }
                };
                matches.extend((0..count).map(|ordinal| FindMatch {
                    row_ix,
                    row_id: row.id.clone(),
                    ordinal,
                }));
            }
        }
        find.counts.retain(|id, _| live.contains(id));
        let changed = matches != find.matches;
        find.active = if query_changed {
            let from = previous.as_ref().map_or(top_row, |m| m.row_ix);
            chat_find::first_index_from_row(from, &matches)
        } else if self.landing.is_some() {
            // The search result's own match is not loaded yet.
            None
        } else {
            chat_find::resolve_active(previous.as_ref(), previous_index, &matches)
        };
        find.matches = matches;
        if query_changed {
            self.reveal_find_match(cx);
        }
        if changed || query_changed {
            cx.notify();
        }
    }

    pub(super) fn step_find(&mut self, direction: isize, cx: &mut Context<Self>) {
        let Some(find) = self.find.as_mut() else {
            return;
        };
        let current = find.active.map_or(-1, |ix| ix as isize);
        let start = if find.active.is_none() && direction < 0 {
            0
        } else {
            current
        };
        find.active = chat_find::wrap_index(start + direction, find.matches.len());
        if find.active.is_some() {
            // The reader moved on from a search result still being loaded.
            self.landing = None;
        }
        self.reveal_find_match(cx);
        cx.notify();
    }

    fn reveal_find_match(&mut self, cx: &mut Context<Self>) {
        let Some(row_ix) = self
            .find
            .as_ref()
            .and_then(|find| find.active.and_then(|ix| find.matches.get(ix)))
            .map(|m| m.row_ix)
        else {
            return;
        };
        self.unfold_row(row_ix);
        self.begin_scroll_navigation();
        if self.list.bounds_for_item(row_ix).is_none() {
            self.put_row_at_top(row_ix);
        }
        // Where the match itself is shows once its row is painted.
        chat_find::take_active_bounds();
        if let Some(find) = self.find.as_mut() {
            find.settle = SETTLE_FRAMES;
        }
        Self::draw_again(cx);
    }

    /// Put a row at the top. The list's own reveal adds up row heights, and rows
    /// that were never on screen have none yet.
    fn put_row_at_top(&self, row_ix: usize) {
        self.list.scroll_to(ListOffset {
            item_ix: row_ix,
            offset_in_item: px(-self.own_send_inset(row_ix)),
        });
    }

    /// Ask for another frame; a plain notify while drawing would be dropped.
    fn draw_again(cx: &mut Context<Self>) {
        let transcript = cx.weak_entity();
        cx.defer(move |cx| {
            transcript.update(cx, |_, cx| cx.notify()).ok();
        });
    }

    /// Once the revealed match has been painted, move it clear of what covers the
    /// chat: the titlebar and this bar above, the composer below.
    fn settle_find_match(&mut self, cx: &mut Context<Self>) {
        let painted = chat_find::take_active_bounds();
        let Some(find) = self.find.as_mut().filter(|find| find.settle > 0) else {
            return;
        };
        if let Some(found) = painted {
            find.settle = 0;
            let view = self.list.viewport_bounds();
            let top = view.top() + px(OWN_SEND_TOP_INSET_PX + FIND_BAR_CLEARANCE_PX);
            let bottom =
                view.bottom() - px(self.bottom_clearance + Theme::TRANSCRIPT_FADE_BAND + 8.0);
            let start = self.list.logical_scroll_top();
            if start.item_ix == 0
                && found.top() + start.offset_in_item < top
                && found.right() > find.bounds.get().left()
            {
                find.room = true;
                self.list.remeasure_items(0..1);
                self.list.scroll_to(ListOffset::default());
                Self::draw_again(cx);
            } else if found.top() < top || found.bottom() > bottom {
                // A third of the way down leaves room to read what led to it. Rows
                // further above than the overdraw have no height to scroll by.
                let lead = (view.size.height / 3.).min(px(OVERDRAW_PX - 20.));
                self.list
                    .scroll_by(found.top() - top.max(view.top() + lead));
                Self::draw_again(cx);
            }
            return;
        }
        find.settle -= 1;
        let row_ix = find.active.and_then(|ix| find.matches.get(ix));
        // Not on screen after a full frame, whatever the list thought.
        if find.settle + 2 == SETTLE_FRAMES
            && let Some(row_ix) = row_ix.map(|found| found.row_ix)
        {
            self.put_row_at_top(row_ix);
        }
        Self::draw_again(cx);
    }

    /// The bar's overlay, and this frame's highlight for the painter.
    pub(super) fn render_find_bar(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let surface = cx.entity_id().as_u64();
        if self.find.is_some() {
            self.settle_find_match(cx);
            // Rows may have changed since the last frame (streaming, replay).
            self.refresh_find(false, cx);
            self.land_on_target(cx);
        }
        let Some(find) = self.find.as_ref() else {
            chat_find::clear_highlight(surface);
            return None;
        };
        let theme = Theme::of(cx).for_popup();
        let total = find.matches.len();
        let active = find.active.and_then(|ix| find.matches.get(ix));
        chat_find::set_highlight(chat_find::Highlight {
            surface,
            needle: find.needle.clone(),
            active: active.map(|m| (m.row_id.clone(), m.ordinal)),
            wash: theme.accent.opacity(0.26),
            active_fill: theme.accent_strong,
            active_text: theme.on_accent,
        });
        let count: SharedString = if find.needle.is_empty() {
            SharedString::default()
        } else if total == 0 {
            tr(cx, msg::chat::find_in_chat_no_results).into()
        } else {
            let current = find.active.map_or(0, |ix| ix + 1);
            tr(cx, |l10n| {
                msg::chat::find_in_chat_count(l10n, current as i64, total as i64)
            })
            .into()
        };
        let button = |id: &'static str, glyph: &'static str, label: String, enabled: bool| {
            div()
                .id(id)
                .flex_none()
                .size(px(28.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.0))
                .role(gpui::Role::Button)
                .aria_label(label.clone())
                .tip(label)
                .when(enabled, |el| {
                    el.cursor_pointer()
                        .hover(|style| style.bg(theme.element_hover))
                })
                .child(
                    crate::icons::icon(glyph)
                        .size(px(16.0))
                        .text_color(if enabled {
                            theme.text_muted
                        } else {
                            theme.text_faint
                        }),
                )
        };
        let has_matches = total > 0;
        let bar = popover::popover_card(&theme)
            .id("chat-find-bar")
            .key_context("ChatFind")
            .occlude()
            .h(px(36.0))
            .rounded(px(12.0))
            .p(px(4.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close_find(cx);
                }
            }))
            .child(
                div()
                    .w(px(176.0))
                    .min_w_0()
                    .h(px(28.0))
                    .flex()
                    .items_center()
                    .px(px(8.0))
                    .rounded(px(8.0))
                    .bg(crate::theme::ink(0.04))
                    .child(find.input.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .min_w(px(56.0))
                    .px(px(6.0))
                    .text_size(px(12.0))
                    .text_center()
                    .text_color(if total == 0 {
                        theme.text_muted.opacity(0.7)
                    } else {
                        theme.text_muted
                    })
                    .child(count),
            )
            .child(
                button(
                    "chat-find-previous",
                    crate::icons::ALT_ARROW_UP,
                    tr(cx, msg::chat::find_in_chat_previous),
                    has_matches,
                )
                .on_click(cx.listener(|this, _, _, cx| this.step_find(-1, cx))),
            )
            .child(
                button(
                    "chat-find-next",
                    crate::icons::ALT_ARROW_DOWN,
                    tr(cx, msg::chat::find_in_chat_next),
                    has_matches,
                )
                .on_click(cx.listener(|this, _, _, cx| this.step_find(1, cx))),
            )
            .child(
                button(
                    "chat-find-close",
                    crate::icons::CLOSE,
                    tr(cx, msg::chat::find_in_chat_close),
                    true,
                )
                .on_click(cx.listener(|this, _, _, cx| this.close_find(cx))),
            );
        let bounds = find.bounds.clone();
        Some(
            div()
                .on_children_prepainted(move |bar, _, _| {
                    if let Some(bar) = bar.first() {
                        bounds.set(*bar);
                    }
                })
                .absolute()
                .top(px(Theme::TITLEBAR_HEIGHT + 8.0))
                .right(px(12.0))
                .child(bar)
                .into_any_element(),
        )
    }

    #[cfg(any(test, feature = "browser-fixture"))]
    pub(crate) fn set_find_query(&mut self, query: &str, cx: &mut Context<Self>) {
        if let Some(find) = &self.find {
            find.input
                .update(cx, |input, cx| input.set_value(query.into(), cx));
        }
        if let Some(find) = self.find.as_mut() {
            find.needle = chat_find::normalize_query(query);
            find.counts.clear();
            find.active = None;
        }
        self.refresh_find(false, cx);
        if let Some(find) = self.find.as_mut() {
            find.active = chat_find::first_index_from_row(0, &find.matches);
        }
        #[cfg(feature = "browser-fixture")]
        self.step_find(0, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{assistant, cloud_chat_state, text_part, tool_part};
    use super::*;

    fn user(id: &str, text: &str) -> SessionMessageEntry {
        let mut entry = assistant(id, MessageStatus::Complete, vec![text_part("t", text)]);
        entry.role = MessageRole::User;
        entry
    }

    fn reply(id: &str, text: &str) -> SessionMessageEntry {
        assistant(id, MessageStatus::Complete, vec![text_part("t", text)])
    }

    /// An open chat with these messages, in a window of this width.
    fn chat<'a>(
        entries: Vec<SessionMessageEntry>,
        width: f32,
        cx: &'a mut gpui::TestAppContext,
    ) -> (
        Entity<AppState>,
        Entity<Transcript>,
        &'a mut gpui::VisualTestContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::dark());
            crate::settings::init(Default::default(), dir.path(), cx);
        });
        let state = cloud_chat_state(cx, "computer");
        state.update(cx, |state, _| state.apply_transcript(entries));
        let (view, cx) = cx.add_window_view(|_, cx| Transcript::new(state.clone(), cx));
        cx.simulate_resize(gpui::size(px(width), px(700.)));
        cx.run_until_parked();
        (state, view, cx)
    }

    fn open_at(
        view: &Entity<Transcript>,
        (message, part, find): (&str, &str, &str),
        cx: &mut gpui::VisualTestContext,
    ) {
        let target = MessageTarget {
            chat_id: "cloud-chat".into(),
            message_id: message.into(),
            part_id: part.into(),
            find: find.into(),
        };
        view.update_in(cx, |view, window, cx| {
            view.open_at_message(target, window, cx)
        });
        for _ in 0..8 {
            view.update(cx, |_, cx| cx.notify());
            cx.run_until_parked();
        }
    }

    /// The row the highlighted match is in.
    fn at(view: &Entity<Transcript>, cx: &mut gpui::VisualTestContext) -> Option<String> {
        view.read_with(cx, |view, _| {
            let find = view.find.as_ref()?;
            Some(find.matches.get(find.active?)?.row_id.to_string())
        })
    }

    #[gpui::test]
    fn a_result_in_folded_work_opens_the_fold(cx: &mut gpui::TestAppContext) {
        let work = assistant(
            "reply",
            MessageStatus::Complete,
            vec![
                text_part("note", "The limiter is not involved."),
                tool_part("tool", "ls"),
                text_part("answer", "It was the limiter after all."),
            ],
        );
        let (_state, view, cx) = chat(vec![user("ask", "Why?"), work], 900., cx);
        let folded = |view: &Transcript| {
            let rows = view.row_model.rows();
            !rows.iter().any(|row| row.id.starts_with("reply#note."))
        };
        assert!(view.read_with(cx, |view, _| folded(view)));
        open_at(&view, ("reply", "note", "limiter"), cx);
        assert!(!view.read_with(cx, |view, _| folded(view)));
        assert_eq!(at(&view, cx).as_deref(), Some("reply#note.0"));
    }

    #[gpui::test]
    fn a_result_older_than_the_loaded_history_loads_back_to_it(cx: &mut gpui::TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        cx.update(gpui_tokio::init);
        let recent = vec![user("new", "The limiter again"), reply("last", "Yes")];
        let (state, view, cx) = chat(recent.clone(), 900., cx);
        let (send, _requests) = tokio::sync::mpsc::channel(256);
        let (_reply, receive) = tokio::sync::mpsc::channel(256);
        let client = zuse_rpc::RpcClient::new(send, receive);
        state.update(cx, |state, _| {
            state.set_test_engine(crate::state::EngineHandle::from_test_client(client));
            state.test_history(true);
        });
        open_at(&view, ("old", "t", "limiter"), cx);
        let asked = state.update(cx, |state, _| state.test_history(false));
        assert_eq!(asked.as_deref(), Some("old"));
        assert_eq!(at(&view, cx), None, "not on the newer match meanwhile");
        let mut all = vec![user("first", "Hi"), reply("old", "It is the limiter")];
        all.extend(recent);
        state.update(cx, |state, cx| {
            state.apply_transcript(all);
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(at(&view, cx).as_deref(), Some("old#t.0"));

        // Another query typed while a message is still loading takes its place.
        state.update(cx, |state, _| state.test_history(true));
        open_at(&view, ("older", "t", "limiter"), cx);
        assert!(view.read_with(cx, |view, _| view.landing.is_some()));
        let input = view.read_with(cx, |view, _| view.find.as_ref().unwrap().input.clone());
        input.update(cx, |input, cx| input.set_value("yes".into(), cx));
        cx.run_until_parked();
        input.update(cx, |_, cx| cx.emit(Changed));
        cx.run_until_parked();
        assert!(view.read_with(cx, |view, _| view.landing.is_none()));
        assert_eq!(at(&view, cx).as_deref(), Some("last#t.0"));
    }

    #[gpui::test]
    fn leaving_the_chat_closes_the_bar_a_result_opened(cx: &mut gpui::TestAppContext) {
        let (state, view, cx) = chat(vec![user("ask", "The limiter")], 900., cx);
        open_at(&view, ("ask", "t", "limiter"), cx);
        assert!(view.read_with(cx, |view, _| view.find_open()));
        state.update(cx, |state, cx| {
            state.selected_chat = Some("another".into());
            cx.notify();
        });
        cx.run_until_parked();
        assert!(!view.read_with(cx, |view, _| view.find_open()));
    }

    #[gpui::test]
    fn the_first_prompt_makes_room_for_the_bar_over_it(cx: &mut gpui::TestAppContext) {
        let entries = vec![user("ask", "Deploy the train"), reply("done", "Done.")];
        let (_state, view, cx) = chat(entries, 900., cx);
        let gap = |view: &Transcript| view.row_top_gap(0, &view.row_model.rows()[0]);
        let before = view.read_with(cx, |view, _| gap(view));
        // Clear of the bar already.
        open_at(&view, ("done", "t", "done"), cx);
        assert_eq!(view.read_with(cx, |view, _| gap(view)), before);
        open_at(&view, ("ask", "t", "train"), cx);
        let found = chat_find::take_active_bounds().expect("the match");
        let bar = view.read_with(cx, |view, _| view.find.as_ref().unwrap().bounds.get());
        assert!(found.top() >= bar.bottom(), "{found:?} under {bar:?}");
        view.update(cx, |view, cx| view.close_find(cx));
        cx.run_until_parked();
        assert_eq!(view.read_with(cx, |view, _| gap(view)), before);
    }
}
