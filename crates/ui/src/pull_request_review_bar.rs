//! The bar under the changes: how many files are viewed, the drafts waiting,
//! and the button that opens the sheet to finish the review with.
use super::panel::{Tone, blocked, tone};
use super::parts::{draft_dot, main_button, small_button};
use super::*;
use zuse_i18n::messages::review as text;
use zuse_protocol::pull_request_review::{FileViewed, ReviewVerdict};

/// More files than this are one line that fills up, not a step each.
const MOST_STEPS: usize = 24;
const BUTTON_HEIGHT: f32 = 32.0;

/// Whether the sheet is open, and where the press that closed it landed: the
/// same press on the button leaves it closed.
#[derive(Default)]
pub(super) struct ReviewPanel {
    pub(super) open: bool,
    closed_at: Option<gpui::Point<gpui::Pixels>>,
    /// Writing another review, right after one was sent.
    pub(super) again: bool,
    /// The draft last gone to from the bar.
    draft: Option<String>,
}

impl ReviewPanel {
    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    fn toggle(&mut self, pressed_at: gpui::Point<gpui::Pixels>) {
        if self.closed_at.take() != Some(pressed_at) {
            self.open = !self.open;
            self.again = false;
        }
    }
}

fn done_label(l: &zuse_i18n::Localizer, verdict: ReviewVerdict) -> String {
    match verdict {
        ReviewVerdict::Comment => text::done_comment(l),
        ReviewVerdict::Approve => text::done_approve(l),
        ReviewVerdict::RequestChanges => text::done_request_changes(l),
    }
}

impl PullRequestDetailPage {
    /// None on an engine that keeps no reviews, and until the changes are there.
    pub(super) fn review_bar(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let desk = self.desk.read(cx);
        desk.review()?;
        let files = &self.diff.as_ref()?.files;
        let total = files.len();
        let viewed = files
            .iter()
            .filter(|(path, _)| desk.viewed(path) == Some(FileViewed::Viewed))
            .count();
        let drafts = desk.ready(cx).len();
        let waiting = drafts + desk.misplaced().count();
        let block = desk.access().and_then(|access| access.blocked);
        let finished = desk
            .last_sent(cx)
            .filter(|_| desk.misplaced().next().is_none())
            .map(|(verdict, _)| verdict);
        let seen_all = total > 0 && viewed == total;
        let end = match block.filter(|_| waiting == 0) {
            Some(block) => div()
                .debug_selector(|| "pr-review-cannot".into())
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.0))
                .pr(px(8.0))
                .text_size(crate::typography::text_xs())
                .text_color(theme.text_muted)
                .child(
                    crate::icons::icon(crate::icons::INFO_CIRCLE)
                        .size(px(14.0))
                        .flex_none()
                        .text_color(theme.text_muted),
                )
                .child(div().min_w_0().child(tr(cx, |l| blocked(l, block))))
                .into_any_element(),
            None => self.finish_button(finished, waiting > 0 || seen_all, theme, cx),
        };
        let sheet = self.review_panel.open.then(|| self.review_sheet(theme, cx));
        Some(
            div()
                .flex_none()
                .px(px(8.0))
                .pt(px(8.0))
                .pb(px(10.0))
                .child(
                    div()
                        .debug_selector(|| "pr-review-bar".into())
                        .relative()
                        .min_h(px(48.0))
                        .pl(px(16.0))
                        .pr(px(8.0))
                        .py(px(7.0))
                        .rounded(px(14.0))
                        .border_1()
                        .border_color(theme.card_border())
                        .bg(theme.card_bg())
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .text_size(crate::typography::text_sm())
                        .child(progress(viewed, total, theme, cx))
                        .when(drafts > 0, |el| {
                            el.child(self.next_draft_button(drafts, theme, cx))
                        })
                        .child(end)
                        .children(sheet),
                )
                .into_any_element(),
        )
    }

    /// "2 drafts". Every press goes to the next one, in the order of the changes.
    fn next_draft_button(
        &self,
        count: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let label = tr(cx, |l| text::file_drafts_plural(l, count));
        small_button("pr-review-next".into(), label, theme)
            .debug_selector(|| "pr-review-next".into())
            .h(px(BUTTON_HEIGHT))
            .px(px(12.0))
            .rounded(px(9.0))
            .text_size(crate::typography::text_sm())
            .text_color(theme.warning)
            .child(draft_dot(theme))
            .flex_row_reverse()
            .tip(tr(cx, text::next_draft))
            .on_click(cx.listener(|page, _, _, cx| page.show_next_draft(cx)))
    }

    fn show_next_draft(&mut self, cx: &mut Context<Self>) {
        let ids = self.drafts_in_order(cx);
        let last = self.review_panel.draft.as_ref();
        let next = last.and_then(|last| ids.iter().position(|id| id == last));
        let next = next.map_or(0, |ix| (ix + 1) % ids.len().max(1));
        if let Some(id) = ids.get(next).cloned() {
            self.show_draft(&id, cx);
            self.review_panel.draft = Some(id);
        }
    }

    /// Drafts as they come in the changes, then replies to threads that aren't
    /// in them.
    pub(super) fn drafts_in_order(&self, cx: &App) -> Vec<String> {
        let desk = self.desk.read(cx);
        let files = self.diff.as_ref().map(|diff| diff.files.as_slice());
        let placed = desk.placed();
        let replies = self.replies_in_diff(cx);
        let mut ids = desk.ready(cx);
        ids.sort_by_key(|id| {
            let comment = placed.iter().find(|draft| draft.id == *id);
            let reply = replies.iter().find(|(reply, _)| reply == id);
            let spot = comment
                .map(|draft| (&draft.path, draft.line))
                .or(reply.map(|(_, thread)| (&thread.path, thread.line)));
            let Some((path, line)) = spot else {
                return (usize::MAX, u32::MAX);
            };
            let file = files.and_then(|files| files.iter().position(|(p, _)| p == path));
            (file.unwrap_or(usize::MAX), line)
        });
        ids
    }

    /// Opens the sheet, and says what was sent once a review was.
    fn finish_button(
        &self,
        finished: Option<ReviewVerdict>,
        ready: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label = match finished {
            Some(verdict) => tr(cx, |l| done_label(l, verdict)),
            None => tr(cx, text::finish),
        };
        let id = "pr-review-open".to_owned();
        let face = match finished {
            Some(verdict) => {
                let Tone { color, glyph, .. } = tone(verdict, theme);
                small_button(id, label, theme)
                    .flex_row_reverse()
                    .bg(theme.tint(color))
                    .text_color(color)
                    .child(
                        crate::icons::icon(glyph)
                            .size(px(15.0))
                            .flex_none()
                            .text_color(color),
                    )
            }
            None if ready => main_button(id, label, true, theme),
            None => small_button(id, label, theme)
                .bg(theme.ink(0.08))
                .text_color(theme.text),
        };
        face.debug_selector(|| "pr-review-open".into())
            .aria_expanded(self.review_panel.open)
            .h(px(BUTTON_HEIGHT))
            .px(px(14.0))
            .rounded(px(9.0))
            .text_size(crate::typography::text_sm())
            .font_weight(gpui::FontWeight::MEDIUM)
            .on_click(cx.listener(|page, event: &gpui::ClickEvent, window, cx| {
                page.review_panel.toggle(match event {
                    gpui::ClickEvent::Mouse(click) => click.down.position,
                    _ => event.position(),
                });
                // Ready to write, and Escape closes it.
                if page.review_panel.open {
                    let summary = page.desk.read(cx).summary().clone();
                    window.focus(&summary.read(cx).focus_handle(cx), cx);
                }
                page.files_expanded = false;
                page.commits_open = false;
                cx.notify();
            }))
            .into_any_element()
    }

    pub(super) fn close_review(
        &mut self,
        pressed_at: Option<gpui::Point<gpui::Pixels>>,
        cx: &mut Context<Self>,
    ) {
        self.review_panel.open = false;
        self.review_panel.closed_at = pressed_at;
        cx.notify();
    }
}

/// How many files are viewed: a step for each, and the number.
fn progress(viewed: usize, total: usize, theme: &Theme, cx: &App) -> gpui::Div {
    let done = total > 0 && viewed == total;
    let steps = total.min(MOST_STEPS);
    let filled = (viewed * steps + total / 2).checked_div(total).unwrap_or(0);
    let label = if done {
        tr(cx, text::viewed_all)
    } else {
        tr(cx, |l| {
            text::viewed_count(l, total.to_string(), viewed.to_string())
        })
    };
    div()
        .debug_selector(|| "pr-review-progress".into())
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(12.0))
        .when(total > 0, |el| {
            el.child(
                div()
                    .min_w_0()
                    .w(px(132.0))
                    .h(px(6.0))
                    .flex()
                    .gap(px(3.0))
                    .overflow_hidden()
                    .children((0..steps).map(|step| {
                        div()
                            .flex_1()
                            .h_full()
                            .rounded(px(3.0))
                            .bg(if step < filled {
                                theme.success
                            } else {
                                theme.ink(0.14)
                            })
                    })),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(if done {
                        theme.success
                    } else {
                        theme.text_muted
                    })
                    .child(label),
            )
        })
}
