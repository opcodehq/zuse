//! Cards under the lines of the Code tab: review threads and the comments
//! being written, with the buttons that answer, resolve and post. Threads in
//! the Activity tab end in the same buttons.
use super::code::{StreamRow, line_numbers};
use super::parts::{
    AVATAR_SIZE, RADIUS, draft_label, field_box, glyph_button, main_button, not_sent_yet,
    small_button, soft_button, speaker,
};
use super::placement::{self, Anchor, Card, Focus};
use super::*;
use crate::pull_request_review::{PickedLines, ReviewPosted};
use std::ops::Range;
use zuse_protocol::ChangeRequestReviewThread;
use zuse_protocol::code_review::FindingSide;
use zuse_protocol::pull_request_review::FileViewed;

const PLUS_SIZE: f32 = 18.0;
/// What someone says starts under their name.
const UNDER_NAME: f32 = AVATAR_SIZE + 10.0;

/// Lines being picked to comment on, while the button is down.
pub(super) struct Picking {
    /// The patch rows around where it began. GitHub takes no comment that
    /// reaches past them.
    hunk: Range<usize>,
    from: u32,
    lines: Focus,
    /// The commits on screen when it began, whose lines these are.
    head: String,
    base: String,
}

/// The patch rows of the hunk that `row` belongs to.
fn hunk_around(rows: &[CodeRow], row: usize) -> Range<usize> {
    let line = |row: &CodeRow| row.role == RowRole::Line;
    let before = rows[..row].iter().rev().take_while(|row| line(row)).count();
    let after = rows[row..].iter().take_while(|row| line(row)).count();
    row - before..row + after
}

/// A comment of a review its author began on GitHub. Only they see it.
pub(super) fn is_draft_on_github(comment: &zuse_protocol::ChangeRequestComment) -> bool {
    comment.state == "PENDING"
}

impl PullRequestDetailPage {
    pub(super) fn watch_desk(&mut self, cx: &mut Context<Self>) {
        self.desk_subscriptions = vec![
            cx.observe(&self.desk, |page, _, cx| page.sync_cards(cx)),
            cx.subscribe(&self.desk, |page, _, _: &ReviewPosted, cx| {
                page.load(true, cx)
            }),
        ];
        self.sync_cards(cx);
    }

    /// Work out which cards sit where. Returns whether any came, went or moved.
    pub(super) fn place_cards(&mut self, cx: &App) -> bool {
        // A single commit has lines of its own, which comments aren't placed on.
        let drafts = if self.selected_commit.is_none() {
            self.desk.read(cx).placed()
        } else {
            Vec::new()
        };
        let detail = self.detail.as_ref();
        let threads = detail.and_then(|detail| detail.review_threads.as_deref());
        let mut anchors = placement::thread_anchors(threads.unwrap_or_default());
        anchors.extend(drafts.iter().enumerate().map(|(ix, draft)| Anchor {
            path: draft.path.clone(),
            side: draft.side,
            line: draft.line,
            card: Card::Draft(ix),
        }));
        self.review.commented = drafts
            .iter()
            .filter(|draft| draft.open)
            .map(|draft| Focus::new(draft.path.clone(), draft.side, draft.start, draft.line))
            .collect();
        self.review.drafts = drafts;
        let moved = anchors != self.review.anchors;
        self.review.anchors = anchors;
        moved
    }

    /// The lines being picked, and those of the comments being written.
    pub(super) fn commented_lines(&self) -> impl Iterator<Item = &Focus> {
        let picking = self.review.picking.as_ref().map(|picking| &picking.lines);
        picking.into_iter().chain(&self.review.commented)
    }

    /// A line of the diff with a button to comment on it. Pulling the button
    /// over more lines comments on all of them.
    pub(super) fn commentable(
        &self,
        index: usize,
        row: StreamRow,
        rendered: AnyElement,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(diff) = &self.diff else {
            return rendered;
        };
        if self.selected_commit.is_some() || !self.desk.read(cx).can_comment() {
            return rendered;
        }
        let numbers = |ix: usize| line_numbers(&diff.rows[ix]);
        // The patch row and side each part of the line stands for.
        let parts: Vec<(usize, FindingSide)> = match row {
            StreamRow::Row(ix) => {
                let side = match numbers(ix).new {
                    Some(_) => FindingSide::New,
                    None => FindingSide::Old,
                };
                vec![(ix, side)]
            }
            StreamRow::Pair(file, pair) => {
                let (left, right) = diff.pairs[file][pair];
                let left = left.map(|ix| (ix as usize, FindingSide::Old));
                let right = right.map(|ix| (ix as usize, FindingSide::New));
                left.into_iter().chain(right).collect()
            }
            _ => return rendered,
        };
        let split = matches!(row, StreamRow::Pair(..));
        let label = tr(cx, msg::review::comment_on_line);
        let parts = parts.into_iter().filter_map(|(ix, side)| {
            let line = numbers(ix).on(side)?;
            let group = SharedString::from(format!("pr-line-{index}-{side:?}"));
            Some(
                div()
                    .id(group.clone())
                    .group(group.clone())
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .when(!split, |el| el.w_full())
                    .when(split, |el| el.w(gpui::relative(0.5)))
                    .when(split && side == FindingSide::New, |el| {
                        el.left(gpui::relative(0.5))
                    })
                    .on_mouse_move(
                        cx.listener(move |page, event: &gpui::MouseMoveEvent, _, cx| {
                            if event.pressed_button == Some(gpui::MouseButton::Left) {
                                page.pick_to(ix, cx);
                            }
                        }),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("pr-comment-{index}-{side:?}")))
                            .debug_selector(move || format!("pr-comment-line-{side:?}-{line}"))
                            .role(gpui::Role::Button)
                            .aria_label(label.clone())
                            .absolute()
                            .left(px(crate::changes::ACCENT_BAR_WIDTH + 2.0))
                            .top(px(
                                (crate::changes::diff_line_height(theme) - PLUS_SIZE) / 2.0
                            ))
                            .size(px(PLUS_SIZE))
                            .rounded(px(5.0))
                            .bg(theme.accent)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .invisible()
                            .group_hover(group, |style| style.visible())
                            .child(
                                crate::icons::icon(crate::icons::PLUS)
                                    .size(px(12.0))
                                    .text_color(theme.on_accent),
                            )
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(move |page, _, window, cx| {
                                    window.prevent_default();
                                    cx.stop_propagation();
                                    page.pick_from(ix, side, cx);
                                }),
                            ),
                    ),
            )
        });
        div()
            .relative()
            .child(rendered)
            .children(parts)
            .into_any_element()
    }

    fn pick_from(&mut self, row: usize, side: FindingSide, cx: &mut Context<Self>) {
        let (Some(diff), Some(detail)) = (&self.diff, &self.detail) else {
            return;
        };
        let file = diff.files.partition_point(|(_, start)| *start <= row);
        let (Some((path, _)), Some(line)) = (
            file.checked_sub(1).and_then(|file| diff.files.get(file)),
            line_numbers(&diff.rows[row]).on(side),
        ) else {
            return;
        };
        self.review.picking = Some(Picking {
            hunk: hunk_around(&diff.rows, row),
            from: line,
            lines: Focus::new(path.clone(), side, line, line),
            head: detail.head_ref_oid.clone(),
            base: detail.base_ref_oid.clone(),
        });
        cx.notify();
    }

    fn pick_to(&mut self, row: usize, cx: &mut Context<Self>) {
        let (Some(diff), Some(picking)) = (&self.diff, &mut self.review.picking) else {
            return;
        };
        let line = line_numbers(&diff.rows[row]).on(picking.lines.side);
        let Some(line) = line.filter(|_| picking.hunk.contains(&row)) else {
            return;
        };
        let (start, end) = (picking.from.min(line), picking.from.max(line));
        if (picking.lines.start, picking.lines.end) != (start, end) {
            (picking.lines.start, picking.lines.end) = (start, end);
            cx.notify();
        }
    }

    /// The button was let go: write a comment on the lines it went over.
    pub(super) fn finish_picking(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picking) = self.review.picking.take() else {
            return;
        };
        let lines = PickedLines {
            path: picking.lines.path,
            side: picking.lines.side,
            start: picking.lines.start,
            line: picking.lines.end,
            head: picking.head,
            base: picking.base,
        };
        self.desk
            .update(cx, |desk, cx| desk.comment_on(lines, window, cx));
    }

    /// A card in the stream, level with the code past the line number.
    pub(super) fn line_card(
        &self,
        card: Card,
        gutter: f32,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let content = match card {
            Card::Thread(ix) => self.diff_thread(ix, theme, window, cx),
            Card::Draft(ix) => self.review.drafts.get(ix).map(|draft| {
                let lines = Some((draft.start, draft.line));
                self.draft_card(&draft.id, lines, theme, cx)
            }),
        };
        let marker = if self.review.split {
            crate::changes::SPLIT_MARKER_WIDTH
        } else {
            8.0
        };
        div()
            .w_full()
            .pl(px(crate::changes::ACCENT_BAR_WIDTH + gutter + marker))
            .pr(px(12.0))
            .pt(px(8.0))
            .pb(px(12.0))
            .children(content)
            .into_any_element()
    }

    /// A review thread under its line: each comment's author, time and body,
    /// as in the Activity tab.
    fn diff_thread(
        &self,
        ix: usize,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let detail = self.detail.as_ref()?;
        let thread = detail.review_threads.as_deref()?.get(ix)?;
        let resolved = self.is_resolved(thread, cx);
        let replying = self.desk.read(cx).reply_to(&thread.id).is_some();
        let read = self.feedback_expanded.get(&reading(&thread.id)) == Some(&true);
        if resolved && !read && !replying {
            return Some(self.resolved_thread(ix, thread, theme, cx));
        }
        let first = thread_base(detail, ix);
        let last = thread.comments.len().saturating_sub(1);
        let mut comments = div().flex().flex_col();
        for (k, comment) in thread.comments.iter().enumerate() {
            let body = match self.activity_bodies.get(first + k) {
                Some(tree) => rich_text(
                    tree,
                    format!("{}diff-thread-{ix}-{k}", self.selection_prefix),
                    &self.url,
                    theme,
                    window,
                    self.diagrams.clone(),
                    cx.weak_entity(),
                    false,
                ),
                None => div()
                    .text_size(crate::typography::text_md())
                    .text_color(theme.text)
                    .child(SensitiveText::new(comment.body.clone()))
                    .into_any_element(),
            };
            let who = speaker(
                &comment.author.login,
                format!("pr-diff-thread-{ix}-{k}"),
                theme,
            );
            let when = if is_draft_on_github(comment) {
                draft_label(tr(cx, msg::review::draft_on_github), theme)
            } else {
                div()
                    .text_color(theme.text_faint)
                    .child(activity_time(&comment.created_at))
            };
            comments = comments.child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .pb(px(14.0))
                    // A line from one person to the next, so a thread reads
                    // as one conversation.
                    .when(k < last, |el| {
                        el.child(
                            div()
                                .absolute()
                                .top(px(AVATAR_SIZE + 6.0))
                                .bottom(px(6.0))
                                .left(px(AVATAR_SIZE / 2.0 - 0.5))
                                .w(px(1.0))
                                .bg(theme.separator()),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .text_size(crate::typography::text_xs())
                            .children(who)
                            .child(when),
                    )
                    .child(div().min_w_0().pl(px(UNDER_NAME)).child(body)),
            );
        }
        Some(
            div()
                .id(("pr-diff-thread", ix))
                .debug_selector(move || format!("pr-diff-thread-{ix}"))
                .flex()
                .flex_col()
                .px(px(16.0))
                .pt(px(14.0))
                .pb(px(if replying { 16.0 } else { 14.0 }))
                .rounded(px(RADIUS))
                .bg(theme.ink(0.05))
                .when(resolved, |el| {
                    el.child(
                        div()
                            .mb(px(8.0))
                            .child(resolved_line(ix, thread, None, theme, cx)),
                    )
                })
                .child(comments)
                .children(self.thread_actions(ix, thread, theme, cx).map(|actions| {
                    div()
                        .when(!replying, |el| el.pl(px(UNDER_NAME)))
                        .child(actions)
                }))
                .into_any_element(),
        )
    }

    /// A resolved thread is one quiet line, until someone wants to read it.
    fn resolved_thread(
        &self,
        ix: usize,
        thread: &ChangeRequestReviewThread,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let said = thread.comments.first().map(|comment| {
            let words = handoff::plain(&comment.body);
            format!("{}: {words}", comment.author.login)
        });
        div()
            .id(("pr-diff-thread", ix))
            .debug_selector(move || format!("pr-diff-thread-{ix}"))
            .pl(px(16.0))
            .pr(px(6.0))
            .py(px(6.0))
            .rounded(px(RADIUS))
            .bg(theme.ink(0.05))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(resolved_line(ix, thread, said, theme, cx)),
            )
            .children(self.resolve_button(ix, thread, theme, cx))
            .into_any_element()
    }

    /// Whether a thread is resolved, counting a press GitHub hasn't shown yet.
    pub(super) fn is_resolved(&self, thread: &ChangeRequestReviewThread, cx: &App) -> bool {
        let pressed = self.desk.read(cx).resolved(&thread.id);
        pressed.unwrap_or(thread.is_resolved)
    }

    /// What can be done with a thread: the reply being written, or where to
    /// start one, hand it to the agent, resolve and reopen. None when it's
    /// only for reading.
    pub(super) fn thread_actions(
        &self,
        ix: usize,
        thread: &ChangeRequestReviewThread,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if thread.comments.first().is_some_and(is_draft_on_github) {
            return None;
        }
        let desk = self.desk.read(cx);
        let answerable = desk.review().is_some() && !thread.id.is_empty();
        if let Some(id) = desk.reply_to(&thread.id).filter(|_| answerable) {
            return Some(self.draft_card(&id, None, theme, cx));
        }
        let can_reply = answerable && desk.can_comment() && thread.viewer_can_reply != Some(false);
        let change = self.resolve_button(ix, thread, theme, cx);
        let address = (!self.is_resolved(thread, cx)).then(|| {
            let id = thread.id.clone();
            soft_button(
                format!("pr-thread-address-{ix}"),
                tr(cx, msg::review::address),
                theme,
            )
            .debug_selector(move || format!("pr-thread-address-{ix}"))
            .tip(tr(cx, msg::review::address_detail))
            .on_click(cx.listener(move |page, _, window, cx| {
                page.address_thread(ix, &id, window, cx);
            }))
        });
        if !can_reply && change.is_none() && address.is_none() {
            return None;
        }
        let reply = thread.id.clone();
        // Answering starts in what looks like a field, because it becomes one.
        let field = can_reply.then(|| {
            div()
                .id(SharedString::from(format!("pr-thread-reply-{ix}")))
                .debug_selector(move || format!("pr-thread-reply-{ix}"))
                .role(gpui::Role::Button)
                .aria_label(tr(cx, msg::review::reply))
                .tab_index(0)
                .flex_1()
                .min_w_0()
                .h(px(32.0))
                .px(px(12.0))
                .rounded(px(8.0))
                .bg(theme.ink(0.05))
                .border_1()
                .border_color(gpui::transparent_black())
                .focus_visible(|style| style.border_color(theme.accent))
                .hover(|style| style.bg(theme.ink(0.09)))
                .flex()
                .items_center()
                .cursor_text()
                .text_size(crate::typography::text_sm())
                .text_color(theme.text_faint)
                .child(tr(cx, msg::review::reply_field))
                .on_click(cx.listener(move |page, _, window, cx| {
                    page.desk
                        .update(cx, |desk, cx| desk.reply(&reply, window, cx));
                }))
        });
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .children(field)
                .children(address)
                .children(change)
                .into_any_element(),
        )
    }

    /// Whether this account may resolve the thread, or reopen a resolved one.
    pub(super) fn can_settle(&self, thread: &ChangeRequestReviewThread, cx: &App) -> bool {
        let allowed = if self.is_resolved(thread, cx) {
            thread.viewer_can_unresolve
        } else {
            thread.viewer_can_resolve
        };
        self.desk.read(cx).review().is_some() && allowed == Some(true)
    }

    /// Resolve or reopen a thread on GitHub. It folds as it would had it
    /// always been so.
    pub(super) fn settle(&mut self, id: String, resolved: bool, cx: &mut Context<Self>) {
        self.feedback_expanded.remove(&reading(&id));
        self.desk
            .update(cx, |desk, cx| desk.resolve(id, resolved, cx));
    }

    /// Resolve or reopen, for who may.
    fn resolve_button(
        &self,
        ix: usize,
        thread: &ChangeRequestReviewThread,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        if !self.can_settle(thread, cx) {
            return None;
        }
        let resolved = self.is_resolved(thread, cx);
        let label = if resolved {
            tr(cx, msg::review::reopen)
        } else {
            tr(cx, msg::review::resolve)
        };
        let id = thread.id.clone();
        Some(
            soft_button(format!("pr-thread-resolve-{ix}"), label, theme)
                .debug_selector(move || format!("pr-thread-resolve-{ix}"))
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.settle(id.clone(), !resolved, cx);
                })),
        )
    }

    /// A comment being written, or waiting to be sent. It says it is a draft
    /// for as long as it is one. `lines` are the ones it is about; a reply has
    /// none.
    fn draft_card(
        &self,
        id: &str,
        lines: Option<(u32, u32)>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let desk = self.desk.read(cx);
        let sending = desk.is_sending(Some(id));
        let input = desk.editor(id).filter(|_| !sending).cloned();
        let text = desk.text(id, cx);
        let login = desk.access().map(|access| access.login.clone());
        let status = if sending {
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_color(theme.text_muted)
                .child(crate::loaders::mini_glyph_spinner(
                    format!("pr-draft-sending-{id}"),
                    1.5,
                    theme.loader_glyph(),
                    cx.entity_id(),
                    cx,
                ))
                .child(tr(cx, msg::review::posting))
        } else {
            draft_label(tr(cx, msg::review::draft), theme)
        };
        let range = lines.filter(|(start, line)| start < line);
        let range = range.map(|(start, line)| {
            let range = tr(cx, |l| {
                msg::review::lines(l, line.to_string(), start.to_string())
            });
            div()
                .min_w_0()
                .truncate()
                .text_color(theme.text_faint)
                .child(range)
        });
        let name = login.map(|login| speaker(&login, format!("pr-draft-by-{id}"), theme));
        let header = div()
            .min_h(px(24.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .text_size(crate::typography::text_xs())
            .children(name.into_iter().flatten())
            .child(status)
            .children(range);
        let header = if sending || input.is_some() {
            header
        } else {
            header
                .child(div().flex_1())
                .child(self.closed_draft_actions(id, theme, cx))
        };
        // While it is written, the card itself is the field.
        let written = id.to_owned();
        let body = match &input {
            Some(input) => div()
                .on_key_down(cx.listener(move |page, event: &gpui::KeyDownEvent, _, cx| {
                    let key = &event.keystroke;
                    if key.key == "enter" && key.modifiers.secondary() {
                        page.desk.update(cx, |desk, cx| desk.done(&written, cx));
                        cx.stop_propagation();
                    }
                }))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(field_box(input, 44.0, cx))
                .child(self.open_draft_actions(id, theme, cx)),
            None => div()
                .pr(px(6.0))
                .text_size(crate::typography::text_md())
                .text_color(theme.text)
                .child(SensitiveText::new(text)),
        };
        not_sent_yet(theme)
            .id(SharedString::from(format!("pr-draft-{id}")))
            .debug_selector(|| "pr-draft".into())
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .pl(px(16.0))
            .pr(px(10.0))
            .pt(px(10.0))
            .pb(px(if input.is_some() { 10.0 } else { 14.0 }))
            .when(input.is_some(), |el| {
                el.border_color(theme.warning.opacity(0.6))
            })
            .child(header)
            .child(div().min_w_0().pl(px(UNDER_NAME)).child(body))
            .into_any_element()
    }

    /// Beside a finished draft's name: post it on its own, edit, delete.
    fn closed_draft_actions(&self, id: &str, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let (edit, delete) = (id.to_owned(), id.to_owned());
        div()
            .flex()
            .items_center()
            .gap(px(2.0))
            .children(self.post_now(id, theme, cx))
            .child(
                glyph_button(
                    format!("pr-draft-edit-{id}"),
                    crate::icons::PEN,
                    tr(cx, msg::review::edit),
                    theme,
                )
                .debug_selector(|| "pr-draft-edit".into())
                .on_click(cx.listener(move |page, _, window, cx| {
                    page.desk
                        .update(cx, |desk, cx| desk.change(&edit, window, cx));
                })),
            )
            .child(
                glyph_button(
                    format!("pr-draft-delete-{id}"),
                    crate::icons::TRASH_BIN_MINIMALISTIC,
                    tr(cx, msg::review::delete),
                    theme,
                )
                .debug_selector(|| "pr-draft-delete".into())
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.desk.update(cx, |desk, cx| desk.discard(&delete, cx));
                })),
            )
    }

    /// Under the text being written: delete it, post it on its own, or keep
    /// it for the review.
    fn open_draft_actions(&self, id: &str, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let empty = self.desk.read(cx).text(id, cx).trim().is_empty();
        let (delete, done) = (id.to_owned(), id.to_owned());
        let label = tr(cx, msg::review::delete);
        let id_of = |name: &str| format!("pr-draft-{name}-{id}");
        let bin = crate::icons::TRASH_BIN_MINIMALISTIC;
        div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(
                glyph_button(id_of("delete"), bin, label, theme)
                    .debug_selector(|| "pr-draft-delete".into())
                    // Its icon lines up with the text above it.
                    .ml(px(-6.0))
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.desk.update(cx, |desk, cx| desk.discard(&delete, cx));
                    })),
            )
            .child(div().flex_1())
            .children(self.post_now(id, theme, cx))
            .child(
                main_button(id_of("add"), tr(cx, msg::review::add), !empty, theme)
                    .debug_selector(|| "pr-draft-add".into())
                    .on_click(cx.listener(move |page, _, _, cx| {
                        if !empty {
                            page.desk.update(cx, |desk, cx| desk.done(&done, cx));
                        }
                    })),
            )
    }

    /// The button that posts one comment to GitHub right away, once there is
    /// something to post and nothing else is on its way.
    fn post_now(
        &self,
        id: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let desk = self.desk.read(cx);
        if desk.is_busy() || desk.text(id, cx).trim().is_empty() {
            return None;
        }
        let post = id.to_owned();
        let label = tr(cx, msg::review::post_now);
        Some(
            small_button(format!("pr-draft-post-{id}"), label, theme)
                .debug_selector(|| "pr-draft-post".into())
                .tip(tr(cx, msg::review::post_now_detail))
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.post(Some(post.clone()), cx);
                })),
        )
    }

    /// Go to a comment being written, or to the thread it answers: in the
    /// diff, or in the conversation when that thread has no line there.
    pub(super) fn show_draft(&mut self, id: &str, cx: &mut Context<Self>) {
        let desk = self.desk.read(cx);
        if let Some(draft) = desk.placed().into_iter().find(|draft| draft.id == id) {
            let lines = Focus::new(draft.path, draft.side, draft.start, draft.line);
            return self.show_lines(lines, cx);
        }
        let threads = self
            .detail
            .as_ref()
            .and_then(|d| d.review_threads.as_deref());
        let threads = threads.unwrap_or_default();
        let answers =
            |thread: &ChangeRequestReviewThread| desk.reply_to(&thread.id).as_deref() == Some(id);
        let Some(ix) = threads.iter().position(answers) else {
            return;
        };
        let mut anchors = placement::thread_anchors(threads).into_iter();
        if let Some(anchor) = anchors.find(|anchor| anchor.card == Card::Thread(ix)) {
            let lines = Focus::new(anchor.path, anchor.side, anchor.line, anchor.line);
            return self.show_lines(lines, cx);
        }
        let thread = &threads[ix];
        let key = (
            format!("thread-{}", thread.id),
            self.is_resolved(thread, cx),
        );
        self.feedback_expanded.insert(key, true);
        self.reveal_activity(cx);
    }

    /// Post one comment, or the whole review, about the commit on screen.
    pub(super) fn post(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        let Some(detail) = &self.detail else { return };
        let head = detail.head_ref_oid.clone();
        self.desk.update(cx, |desk, cx| desk.post(id, head, cx));
    }

    /// The replies being written to threads in the changes, and where those are.
    pub(super) fn replies_in_diff(&self, cx: &App) -> Vec<(String, &Anchor)> {
        let detail = self.detail.as_ref();
        let threads = detail.and_then(|detail| detail.review_threads.as_deref());
        let desk = self.desk.read(cx);
        let anchors = self.review.anchors.iter();
        anchors
            .filter_map(|anchor| {
                let Card::Thread(ix) = anchor.card else {
                    return None;
                };
                Some((desk.reply_to(&threads?.get(ix)?.id)?, anchor))
            })
            .collect()
    }

    /// How many drafts a file has, for its header while it's folded.
    pub(super) fn file_drafts(&self, path: &str, theme: &Theme, cx: &App) -> Option<AnyElement> {
        let drafts = &self.review.drafts;
        let comments = drafts.iter().filter(|draft| draft.path == path).count();
        let replies = self.replies_in_diff(cx);
        let count = comments + replies.iter().filter(|(_, at)| at.path == path).count();
        (count > 0).then(|| {
            let label = tr(cx, |l| msg::review::file_drafts_plural(l, count));
            // The dot already says draft where the file's name needs the room.
            let shown = if self.is_compact() {
                count.to_string()
            } else {
                label.clone()
            };
            draft_label(shown, theme)
                .id("file-drafts")
                .aria_label(label)
                .into_any_element()
        })
    }

    pub(super) fn viewed(&self, path: &str, cx: &App) -> Option<FileViewed> {
        let desk = self.desk.read(cx);
        if desk.review().is_some() {
            return desk.viewed(path);
        }
        // An engine from before reviews can't tell GitHub, so it's only here.
        let viewed = self.review.viewed.contains(path);
        viewed.then_some(FileViewed::Viewed)
    }

    pub(super) fn set_viewed(&mut self, path: String, viewed: bool, cx: &mut Context<Self>) {
        if self.desk.read(cx).review().is_some() {
            self.desk
                .update(cx, |desk, cx| desk.set_viewed(path, viewed, cx));
            return;
        }
        if viewed {
            self.review.viewed.insert(path);
        } else {
            self.review.viewed.remove(&path);
        }
        self.cache.borrow_mut().viewed.insert(
            (self.target.clone(), self.url.clone()),
            self.review.viewed.clone(),
        );
    }
}

/// Whether someone unfolded this resolved thread in the diff to read it.
fn reading(thread: &str) -> (String, bool) {
    (format!("diff-{thread}"), true)
}

/// "Resolved", and while it is folded what it was about. A press folds it or
/// opens it.
fn resolved_line(
    ix: usize,
    thread: &ChangeRequestReviewThread,
    folded: Option<String>,
    theme: &Theme,
    cx: &mut Context<PullRequestDetailPage>,
) -> impl IntoElement + use<> {
    let (key, open) = (reading(&thread.id), folded.is_none());
    div()
        .id(SharedString::from(format!("pr-thread-resolved-{ix}")))
        .debug_selector(move || format!("pr-thread-resolved-{ix}"))
        .role(gpui::Role::Button)
        .aria_expanded(open)
        .tab_index(0)
        .min_w_0()
        .h(px(28.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .cursor_pointer()
        .text_size(crate::typography::text_xs())
        .text_color(theme.text_muted)
        .hover(|style| style.text_color(theme.text))
        .child(
            crate::icons::icon(crate::icons::CHECK_CIRCLE_FILLED)
                .size(px(15.0))
                .flex_none()
                .text_color(theme.success),
        )
        .child(
            div()
                .flex_none()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text)
                .child(tr(cx, msg::review::resolved)),
        )
        .children(folded.map(|said| {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(SensitiveText::new(said))
        }))
        .on_click(cx.listener(move |page, _, _, cx| {
            page.feedback_expanded.insert(key.clone(), !open);
            cx.notify();
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_comment_cannot_reach_past_its_hunk() {
        let patch = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n\
                     @@ -1,2 +1,3 @@\n one\n+two\n three\n@@ -9,1 +10,2 @@\n ten\n+eleven\n";
        let diff = ParsedDiff::new(patch.into());
        let row = |line| {
            let on = |row: &CodeRow| line_numbers(row).on(FindingSide::New) == Some(line);
            diff.rows.iter().position(on).unwrap()
        };
        assert_eq!(hunk_around(&diff.rows, row(2)), row(1)..row(3) + 1);
        assert_eq!(hunk_around(&diff.rows, row(11)), row(10)..row(11) + 1);
    }
}
