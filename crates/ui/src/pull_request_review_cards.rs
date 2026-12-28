//! Cards under the lines of the Code tab: review threads and the comments
//! being written, with the buttons that answer, resolve and post. Threads in
//! the Activity tab end in the same buttons.
use super::code::{StreamRow, line_numbers};
use super::placement::{self, Anchor, Card, Focus};
use super::*;
use crate::pull_request_review::{PickedLines, ReviewPosted};
use std::ops::Range;
use zuse_protocol::ChangeRequestReviewThread;
use zuse_protocol::code_review::FindingSide;
use zuse_protocol::pull_request_review::FileViewed;

const PLUS_SIZE: f32 = 18.0;

/// Lines being picked to comment on, while the button is down.
pub(super) struct Picking {
    /// The patch rows around where it began. GitHub takes no comment that
    /// reaches past them.
    hunk: Range<usize>,
    from: u32,
    lines: Focus,
}

/// The patch rows of the hunk that `row` belongs to.
fn hunk_around(rows: &[CodeRow], row: usize) -> Range<usize> {
    let line = |row: &CodeRow| row.role == RowRole::Line;
    let before = rows[..row].iter().rev().take_while(|row| line(row)).count();
    let after = rows[row..].iter().take_while(|row| line(row)).count();
    row - before..row + after
}

/// A comment waiting for its author, who may only see it on GitHub.
fn is_draft_on_github(thread: &ChangeRequestReviewThread) -> bool {
    let pending = |comment: &zuse_protocol::ChangeRequestComment| comment.state == "PENDING";
    thread.comments.first().is_some_and(pending)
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
        let Some(diff) = &self.diff else { return };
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
        let (Some(picking), Some(detail)) = (self.review.picking.take(), &self.detail) else {
            return;
        };
        let lines = PickedLines {
            path: picking.lines.path,
            side: picking.lines.side,
            start: picking.lines.start,
            line: picking.lines.end,
            head: detail.head_ref_oid.clone(),
            base: detail.base_ref_oid.clone(),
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
            Card::Draft(ix) => self
                .review
                .drafts
                .get(ix)
                .map(|draft| self.draft_card(&draft.id, (draft.start, draft.line), theme, cx)),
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
            .py(px(8.0))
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
        let first = thread_base(detail, ix);
        let mut comments = div().flex().flex_col().when(resolved, |el| el.opacity(0.6));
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
                    .text_size(crate::typography::text_sm())
                    .text_color(theme.text)
                    .child(comment.body.clone())
                    .into_any_element(),
            };
            comments = comments.child(
                div()
                    .when(k > 0, |el| el.border_t_1().border_color(theme.border))
                    .px(px(14.0))
                    .py(px(10.0))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .text_size(crate::typography::text_xs())
                            .child(
                                div()
                                    .text_color(theme.text)
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .child(comment.author.login.clone()),
                            )
                            .child(
                                div()
                                    .text_color(theme.text_faint)
                                    .child(activity_time(&comment.created_at)),
                            )
                            .when(k == 0 && resolved, |el| {
                                el.child(
                                    div()
                                        .text_color(theme.text_faint)
                                        .child(tr(cx, msg::review::resolved)),
                                )
                            }),
                    )
                    .child(body),
            );
        }
        Some(
            div()
                .id(("pr-diff-thread", ix))
                .debug_selector(move || format!("pr-diff-thread-{ix}"))
                .flex()
                .flex_col()
                .border_1()
                .border_color(theme.border)
                .rounded(px(8.0))
                .bg(theme.glass())
                .overflow_hidden()
                .child(comments)
                .children(self.thread_actions(ix, thread, theme, cx).map(|actions| {
                    div()
                        .border_t_1()
                        .border_color(theme.border)
                        .p(px(6.0))
                        .child(actions)
                }))
                .into_any_element(),
        )
    }

    /// Whether a thread is resolved, counting a press GitHub hasn't shown yet.
    pub(super) fn is_resolved(&self, thread: &ChangeRequestReviewThread, cx: &App) -> bool {
        let pressed = self.desk.read(cx).resolved(&thread.id);
        pressed.unwrap_or(thread.is_resolved)
    }

    /// What can be done with a thread: the reply being written, or the
    /// buttons to reply, resolve and reopen. None when it's only for reading.
    pub(super) fn thread_actions(
        &self,
        ix: usize,
        thread: &ChangeRequestReviewThread,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if is_draft_on_github(thread) {
            return Some(
                div()
                    .flex()
                    .child(draft_badge(tr(cx, msg::review::draft_on_github), theme))
                    .into_any_element(),
            );
        }
        let desk = self.desk.read(cx);
        if thread.id.is_empty() || desk.review().is_none() {
            return None;
        }
        if let Some(id) = desk.reply_to(&thread.id) {
            return Some(self.draft_card(&id, (0, 0), theme, cx));
        }
        let can_reply = desk.can_comment() && thread.viewer_can_reply != Some(false);
        let resolved = self.is_resolved(thread, cx);
        let can_change = if resolved {
            thread.viewer_can_unresolve
        } else {
            thread.viewer_can_resolve
        } == Some(true);
        if !can_reply && !can_change {
            return None;
        }
        let (reply, change) = (thread.id.clone(), thread.id.clone());
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .when(can_reply, |el| {
                    let label = tr(cx, msg::review::reply);
                    el.child(
                        small_button(format!("pr-thread-reply-{ix}"), label, theme).on_click(
                            cx.listener(move |page, _, window, cx| {
                                page.desk
                                    .update(cx, |desk, cx| desk.reply(&reply, window, cx));
                            }),
                        ),
                    )
                })
                .when(can_change, |el| {
                    let label = if resolved {
                        tr(cx, msg::review::reopen)
                    } else {
                        tr(cx, msg::review::resolve)
                    };
                    el.child(
                        small_button(format!("pr-thread-resolve-{ix}"), label, theme).on_click(
                            cx.listener(move |page, _, _, cx| {
                                let id = change.clone();
                                page.desk
                                    .update(cx, |desk, cx| desk.resolve(id, !resolved, cx));
                            }),
                        ),
                    )
                })
                .into_any_element(),
        )
    }

    /// A comment being written, or waiting to be sent. It says it is a draft
    /// for as long as it is one.
    pub(super) fn draft_card(
        &self,
        id: &str,
        (start, line): (u32, u32),
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let desk = self.desk.read(cx);
        let sending = desk.is_sending(Some(id)) || desk.is_sending(None);
        let input = desk.editor(id).filter(|_| !sending).cloned();
        let busy = desk.is_busy();
        let text = desk.text(id, cx);
        let empty = text.trim().is_empty();
        let open = input.is_some();
        let status = if sending {
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(crate::typography::text_xs())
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
            draft_badge(tr(cx, msg::review::draft), theme)
        };
        let lines = (start < line).then(|| {
            div()
                .text_size(crate::typography::text_xs())
                .text_color(theme.text_muted)
                .child(tr(cx, |l| {
                    msg::review::lines(l, start.to_string(), line.to_string())
                }))
        });
        let button = |name: &str, label: String| {
            small_button(format!("pr-draft-{name}-{id}"), label, theme).debug_selector({
                let name = format!("pr-draft-{name}");
                move || name
            })
        };
        let (edit, delete, done, post) =
            (id.to_owned(), id.to_owned(), id.to_owned(), id.to_owned());
        let mut actions = div().flex().items_center().gap(px(4.0));
        if !sending {
            if !open {
                actions = actions.child(button("edit", tr(cx, msg::review::edit)).on_click(
                    cx.listener(move |page, _, window, cx| {
                        page.desk
                            .update(cx, |desk, cx| desk.change(&edit, window, cx));
                    }),
                ));
            }
            actions = actions.child(button("delete", tr(cx, msg::review::delete)).on_click(
                cx.listener(move |page, _, _, cx| {
                    page.desk.update(cx, |desk, cx| desk.discard(&delete, cx));
                }),
            ));
            actions = actions.child(div().flex_1());
            if !empty && !busy {
                let tip = tr(cx, msg::review::post_now_detail);
                actions = actions.child(
                    button("post", tr(cx, msg::review::post_now))
                        .tip(tip)
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.post(Some(post.clone()), cx);
                        })),
                );
            }
            if open {
                let label = tr(cx, msg::review::add);
                actions = actions.child(
                    crate::popover::btn_primary(theme, &label)
                        .id(SharedString::from(format!("pr-draft-add-{id}")))
                        .debug_selector(|| "pr-draft-add".into())
                        .role(gpui::Role::Button)
                        .tab_index(0)
                        .when(empty, |el| el.opacity(0.5))
                        .on_click(cx.listener(move |page, _, _, cx| {
                            if !empty {
                                page.desk.update(cx, |desk, cx| desk.done(&done, cx));
                            }
                        })),
                );
            }
        }
        let body = match input {
            Some(input) => {
                let focus = input.read(cx).focus_handle(cx);
                div()
                    .min_h(px(56.0))
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(6.0))
                    .bg(theme.input_glass_bg())
                    .border_1()
                    .border_color(theme.border)
                    .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
                        window.focus(&focus, cx);
                        cx.stop_propagation();
                    })
                    .child(input)
            }
            None => div()
                .text_size(crate::typography::text_sm())
                .text_color(theme.text)
                .child(text),
        };
        div()
            .id(SharedString::from(format!("pr-draft-{id}")))
            .debug_selector(|| "pr-draft".into())
            .w_full()
            .min_w_0()
            .p(px(10.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .rounded(px(8.0))
            .border_1()
            .border_dashed()
            .border_color(theme.warning.opacity(0.45))
            .bg(theme.glass())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(status)
                    .children(lines),
            )
            .child(body)
            .child(actions)
            .into_any_element()
    }

    /// Post one comment, or the whole review, about the commit on screen.
    pub(super) fn post(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        let Some(detail) = &self.detail else { return };
        let head = detail.head_ref_oid.clone();
        self.desk.update(cx, |desk, cx| desk.post(id, head, cx));
    }

    /// How many drafts a file has, for its header while it's folded.
    pub(super) fn file_drafts(&self, path: &str, theme: &Theme, cx: &App) -> Option<AnyElement> {
        let drafts = &self.review.drafts;
        let count = drafts.iter().filter(|draft| draft.path == path).count();
        (count > 0).then(|| {
            let label = tr(cx, |l| msg::review::file_drafts_plural(l, count));
            draft_badge(label, theme).into_any_element()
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

pub(super) fn draft_badge(label: String, theme: &Theme) -> gpui::Div {
    crate::card::badge(label, crate::icons::PEN, theme.warning, theme)
}

pub(super) fn small_button(id: String, label: String, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    widgets::ghost_action(theme)
        .id(SharedString::from(id))
        .role(gpui::Role::Button)
        .aria_label(label.clone())
        .tab_index(0)
        .flex_none()
        .px(px(8.0))
        .focus_visible(|style| style.border_1().border_color(theme.accent))
        .child(label)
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
