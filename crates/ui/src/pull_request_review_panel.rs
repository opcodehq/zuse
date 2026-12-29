//! The sheet that finishes a review: the verdict, the summary and the button
//! that sends it, or what stands in the way. Once sent, it says so. Also the
//! one line that says why something didn't reach GitHub.
use super::parts::{
    RADIUS, draft_dot, field_box, glyph_button, main_button, not_sent_yet, small_button,
};
use super::*;
use crate::pull_request_review::ReviewNotice;
use zuse_i18n::Localizer;
use zuse_i18n::messages::review as text;
use zuse_protocol::pull_request_review::{
    DraftPlace, ReviewBlock, ReviewDraft, ReviewProblem, ReviewProblemKind, ReviewVerdict,
    SentReview,
};

const SHEET_WIDTH: f32 = 440.0;
const SHEET_HEIGHT: f32 = 640.0;
const PADDING: f32 = 16.0;
const RADIO_SIZE: f32 = 16.0;
/// Rows reach past the text on both sides, so their text lines up with
/// everything else.
const ROW_PADDING: f32 = 8.0;
const SEAL_SIZE: f32 = 64.0;

/// How a verdict looks wherever it is shown.
pub(super) struct Tone {
    pub color: gpui::Hsla,
    pub glyph: &'static str,
}

pub(super) fn tone(verdict: ReviewVerdict, theme: &Theme) -> Tone {
    use crate::icons;
    let (color, glyph) = match verdict {
        ReviewVerdict::Comment => (theme.text, icons::CHAT_ROUND_LINE),
        ReviewVerdict::Approve => (theme.success, icons::CHECK_CIRCLE_FILLED),
        ReviewVerdict::RequestChanges => (theme.danger, icons::PEN_NEW_SQUARE),
    };
    Tone { color, glyph }
}

pub(super) fn blocked(l: &Localizer, block: ReviewBlock) -> String {
    match block {
        ReviewBlock::OwnPullRequest => text::blocked_own(l),
        ReviewBlock::Locked => text::blocked_locked(l),
        ReviewBlock::Archived => text::blocked_archived(l),
        ReviewBlock::ReadOnlySignIn => text::blocked_sign_in(l),
        ReviewBlock::Unknown => text::blocked_unknown(l),
    }
}

fn problem(l: &Localizer, problem: &ReviewProblem) -> String {
    match (problem.kind, &problem.detail) {
        (ReviewProblemKind::RateLimited, _) => text::problem_rate_limited(l),
        (ReviewProblemKind::Offline, _) => text::problem_offline(l),
        (ReviewProblemKind::SignedOut, _) => text::problem_signed_out(l),
        (ReviewProblemKind::NotAllowed, _) => text::problem_not_allowed(l),
        (ReviewProblemKind::NewCommits, _) => text::problem_new_commits(l),
        (ReviewProblemKind::Changed, _) => text::problem_changed(l),
        (ReviewProblemKind::Misplaced, _) => text::problem_misplaced(l),
        (ReviewProblemKind::StartedOnGithub, _) => text::problem_started_on_github(l),
        (ReviewProblemKind::Interrupted, _) => text::problem_interrupted(l),
        (ReviewProblemKind::Unconfirmed, _) => text::problem_unconfirmed(l),
        (ReviewProblemKind::Refused, Some(detail)) => text::problem_refused_with(l, detail.clone()),
        (ReviewProblemKind::Refused, None) => text::problem_refused(l),
    }
}

fn said(l: &Localizer, notice: &ReviewNotice) -> String {
    match notice {
        ReviewNotice::Problem(why) => problem(l, why),
        ReviewNotice::Disconnected { sending: true } => text::disconnected_sending(l),
        ReviewNotice::Disconnected { sending: false } => text::disconnected(l),
        ReviewNotice::Said(words) => words.clone(),
    }
}

fn verdict_label(l: &Localizer, verdict: ReviewVerdict) -> String {
    match verdict {
        ReviewVerdict::Comment => text::verdict_comment(l),
        ReviewVerdict::Approve => text::verdict_approve(l),
        ReviewVerdict::RequestChanges => text::verdict_request_changes(l),
    }
}

/// What picking a verdict does.
fn verdict_detail(l: &Localizer, verdict: ReviewVerdict) -> String {
    match verdict {
        ReviewVerdict::Comment => text::detail_comment(l),
        ReviewVerdict::Approve => text::detail_approve(l),
        ReviewVerdict::RequestChanges => text::detail_request_changes(l),
    }
}

fn sent_label(l: &Localizer, verdict: ReviewVerdict) -> String {
    match verdict {
        ReviewVerdict::Comment => text::sent_comment(l),
        ReviewVerdict::Approve => text::sent_approve(l),
        ReviewVerdict::RequestChanges => text::sent_request_changes(l),
    }
}

/// "app.ts:12-14".
fn place_label(path: &str, start: u32, line: u32) -> String {
    if start < line {
        format!("{path}:{start}-{line}")
    } else {
        format!("{path}:{line}")
    }
}

fn small_text(label: String, theme: &Theme) -> gpui::Div {
    div()
        .text_size(crate::typography::text_xs())
        .text_color(theme.text_muted)
        .child(label)
}

fn heading(label: String, theme: &Theme) -> gpui::Div {
    div()
        .text_size(crate::typography::text_lg())
        .text_color(theme.text)
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .child(label)
}

impl PullRequestDetailPage {
    /// The sheet over the bar.
    pub(super) fn review_sheet(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let desk = self.desk.read(cx);
        let sent = desk.last_sent(cx).filter(|_| !self.review_panel.again);
        let sent = sent.map(|(verdict, sent)| (verdict, sent.clone()));
        let body = match sent {
            Some((verdict, sent)) => {
                let left: Vec<ReviewDraft> = desk.misplaced().cloned().collect();
                let mut body = vec![self.sent_card(verdict, &sent, theme, cx)];
                if !left.is_empty() {
                    let left = self.misplaced_comments(&left, theme, cx);
                    body.push(
                        div()
                            .id("pr-review-left")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .p(px(PADDING))
                            .border_t_1()
                            .border_color(theme.border)
                            .text_size(crate::typography::text_sm())
                            .child(left)
                            .into_any_element(),
                    );
                }
                body
            }
            None => self.review_form(theme, cx),
        };
        let sheet = crate::popover::popover_card(theme)
            .id("pr-review-sheet")
            .debug_selector(|| "pr-review-sheet".into())
            .w(px(SHEET_WIDTH))
            .max_h(px(SHEET_HEIGHT))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(RADIUS))
            .bg(crate::popover::surface_bg(theme))
            .occlude()
            .on_mouse_down_out(cx.listener(|page, event: &gpui::MouseDownEvent, _, cx| {
                page.close_review(Some(event.position), cx);
            }))
            .on_key_down(cx.listener(|page, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    page.close_review(None, cx);
                    cx.stop_propagation();
                }
            }))
            .children(body);
        crate::popover::anchored_menu_above_end("pr-review-sheet", sheet.into_any_element(), None)
    }

    /// The head, what is written, and the foot that sends it, with what stands
    /// in the way.
    fn review_form(&self, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let desk = self.desk.read(cx);
        let Some(review) = desk.review() else {
            return Vec::new();
        };
        let started_on_github = review.started_on_github;
        let block = desk.access().and_then(|access| access.blocked);
        let misplaced: Vec<ReviewDraft> = desk.misplaced().cloned().collect();
        let going = self.drafts_in_order(cx);
        let mut body = div()
            .id("pr-review-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(PADDING))
            .flex()
            .flex_col()
            .gap(px(PADDING))
            .text_size(crate::typography::text_sm())
            .children(self.review_notice(theme, cx));
        if let Some(block) = block {
            let why = tr(cx, |l| blocked(l, block));
            body = body.child(widgets::inline_warning(theme, why));
        }
        if let Some(count) = started_on_github {
            let label = tr(cx, |l| text::started_on_github_plural(l, count));
            let import = small_button("pr-review-import".into(), tr(cx, text::import), theme)
                .debug_selector(|| "pr-review-import".into())
                .bg(theme.ink(0.08))
                .text_color(theme.text)
                .on_click(cx.listener(|page, _, _, cx| {
                    page.desk.update(cx, |desk, cx| desk.import(cx));
                }));
            body = body
                .child(widgets::inline_warning(theme, label))
                .child(div().flex().ml(px(19.0)).mt(px(-8.0)).child(import));
        }
        if block.is_none() {
            body = body.child(self.summary_field(theme, cx));
            if !going.is_empty() {
                body = body.child(self.going_comments(&going, theme, cx));
            }
            body = body.child(self.verdicts(theme, cx));
        }
        if !misplaced.is_empty() {
            body = body.child(self.misplaced_comments(&misplaced, theme, cx));
        }
        let mut sheet = vec![self.sheet_head(theme, cx), body.into_any_element()];
        if block.is_none() {
            sheet.push(self.sheet_foot(started_on_github.is_none(), theme, cx));
        }
        sheet
    }

    fn sheet_head(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let close = tr(cx, zuse_i18n::messages::common::close);
        div()
            .flex_none()
            .pl(px(PADDING))
            .pr(px(10.0))
            .py(px(10.0))
            .flex()
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(theme.border)
            .child(heading(tr(cx, text::title), theme).text_size(crate::typography::text_md()))
            .child(
                glyph_button("pr-review-close".into(), crate::icons::CLOSE, close, theme)
                    .on_click(cx.listener(|page, _, _, cx| page.close_review(None, cx))),
            )
            .into_any_element()
    }

    /// What the verdict is about. It is only for reading while it's on its way.
    fn summary_field(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let desk = self.desk.read(cx);
        let summary = desk.summary().clone();
        if desk.is_sending(None) {
            let words = summary.read(cx).text().to_owned();
            return div()
                .when(!words.is_empty(), |el| {
                    el.max_h(px(96.0))
                        .overflow_hidden()
                        .text_color(theme.text_muted)
                        .child(SensitiveText::new(words))
                })
                .into_any_element();
        }
        field_box(&summary, 96.0, cx)
            .id("pr-review-summary")
            .debug_selector(|| "pr-review-summary".into())
            .px(px(12.0))
            .py(px(8.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(theme.ink(0.22))
            .into_any_element()
    }

    /// The one button that sends the review, and beside it where that goes, or
    /// what is still missing.
    fn sheet_foot(&self, free: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let desk = self.desk.read(cx);
        let written = !desk.summary().read(cx).text().trim().is_empty();
        let approves = desk.verdict() == ReviewVerdict::Approve;
        let sendable = approves || written || !desk.ready(cx).is_empty();
        let sending = desk.is_sending(None);
        let ready = sendable && free && !desk.is_busy();
        let beside = match desk.access() {
            None => tr(cx, text::checking),
            Some(_) if !sendable => tr(cx, text::nothing_yet),
            Some(access) => {
                let login = access.login.clone();
                tr(cx, |l| text::posts_as(l, login))
            }
        };
        let label = tr(cx, if sending { text::posting } else { text::send });
        let cancel = tr(cx, zuse_i18n::messages::common::cancel);
        let spinner = sending.then(|| {
            crate::loaders::mini_glyph_spinner(
                "pr-review-sending",
                1.5,
                theme.loader_glyph(),
                cx.entity_id(),
                cx,
            )
            .into_any_element()
        });
        let sized = |button: gpui::Stateful<gpui::Div>| {
            button
                .h(px(32.0))
                .px(px(14.0))
                .rounded(px(6.0))
                .text_size(crate::typography::text_sm())
        };
        div()
            .flex_none()
            .px(px(PADDING))
            .py(px(12.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .border_t_1()
            .border_color(theme.border)
            .child(small_text(beside, theme).flex_1().min_w_0())
            .child(
                sized(small_button("pr-review-cancel".into(), cancel, theme))
                    .border_1()
                    .border_color(theme.ink(0.16))
                    .bg(theme.ink(0.06))
                    .text_color(theme.text)
                    .on_click(cx.listener(|page, _, _, cx| page.close_review(None, cx))),
            )
            .child(
                sized(main_button(
                    "pr-review-send".into(),
                    label,
                    ready || sending,
                    theme,
                ))
                .debug_selector(|| "pr-review-send".into())
                .flex_row_reverse()
                .gap(px(8.0))
                .children(spinner)
                .on_click(cx.listener(move |page, _, _, cx| {
                    if ready {
                        page.post(None, cx);
                    }
                })),
            )
            .into_any_element()
    }

    /// The comments that go with the review, one line each. A press goes to
    /// the comment in the diff.
    fn going_comments(&self, ids: &[String], theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let desk = self.desk.read(cx);
        let placed = desk.placed();
        let rows: Vec<_> = ids
            .iter()
            .map(|id| {
                let lines = placed.iter().find(|draft| draft.id == *id);
                let place = match lines {
                    Some(draft) => {
                        let name = draft.path.rsplit('/').next().unwrap_or_default();
                        place_label(name, draft.start, draft.line)
                    }
                    None => tr(cx, text::reply),
                };
                (id.clone(), desk.text(id, cx), place)
            })
            .collect();
        div()
            .id("pr-review-comments")
            .max_h(px(180.0))
            .overflow_y_scroll()
            .mx(px(-ROW_PADDING))
            .mt(px(-ROW_PADDING))
            .mb(px(-4.0))
            .flex()
            .flex_col()
            .children(rows.into_iter().map(|(id, body, place)| {
                let first_line = body.trim().lines().next().unwrap_or_default().to_owned();
                div()
                    .id(SharedString::from(format!("pr-review-comment-{id}")))
                    .debug_selector(|| "pr-review-comment".into())
                    .role(gpui::Role::Button)
                    .aria_label(format!("{first_line}, {place}"))
                    .tab_index(0)
                    .flex_none()
                    .h(px(30.0))
                    .px(px(ROW_PADDING))
                    .rounded(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.glass_hover()))
                    .child(draft_dot(theme))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(SensitiveText::new(first_line)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .max_w(gpui::relative(0.45))
                            .truncate()
                            .font_family(theme.font_mono.clone())
                            .text_size(px(11.0))
                            .text_color(theme.text_faint)
                            .child(SensitiveText::new(place)),
                    )
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.close_review(None, cx);
                        page.show_draft(&id, cx);
                    }))
            }))
            .into_any_element()
    }

    /// Comment, approve or request changes, each with what it does, and why
    /// some of them can't be picked.
    fn verdicts(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let desk = self.desk.read(cx);
        let (picked, busy) = (desk.verdict(), desk.is_busy());
        let block = desk.access().and_then(|access| access.verdict_blocked);
        let choices = [
            ("pr-verdict-comment", ReviewVerdict::Comment),
            ("pr-verdict-approve", ReviewVerdict::Approve),
            ("pr-verdict-request-changes", ReviewVerdict::RequestChanges),
        ];
        let rows = choices.map(|(id, verdict)| {
            let on = picked == verdict;
            let off = busy || block.is_some() && verdict != ReviewVerdict::Comment;
            let label = tr(cx, |l| verdict_label(l, verdict));
            let detail = tr(cx, |l| verdict_detail(l, verdict));
            let radio = div()
                .flex_none()
                .size(px(RADIO_SIZE))
                .mt(px(2.0))
                .rounded_full()
                .map(|el| match on {
                    true => el.border(px(5.0)).border_color(theme.accent),
                    false => el.border_1().border_color(theme.text_faint),
                });
            div()
                .id(id)
                .debug_selector(move || id.into())
                .role(gpui::Role::RadioButton)
                .aria_label(format!("{label}. {detail}"))
                .aria_selected(on)
                .flex()
                .gap(px(10.0))
                .rounded(px(6.0))
                .child(radio)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme.text)
                                .child(label),
                        )
                        .child(small_text(detail, theme)),
                )
                .when(off, |el| el.opacity(if on { 0.7 } else { 0.45 }))
                .when(!off, |el| {
                    el.tab_index(0)
                        .cursor_pointer()
                        .focus_visible(|style| style.bg(theme.ink(0.08)))
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.desk.update(cx, |desk, cx| desk.pick(verdict, cx));
                        }))
                })
        });
        let why = block.map(|block| {
            small_text(tr(cx, |l| blocked(l, block)), theme).ml(px(RADIO_SIZE + 10.0))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .children(rows)
            .children(why)
    }

    /// Comments whose code is gone: their text, and what to do with it.
    fn misplaced_comments(
        &self,
        drafts: &[ReviewDraft],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = drafts.len();
        let button = |name: &str, id: &str, label: String| {
            small_button(format!("pr-misplaced-{name}-{id}"), label, theme).debug_selector({
                let name = format!("pr-misplaced-{name}");
                move || name
            })
        };
        let rows = drafts.iter().map(|draft| {
            let place = match &draft.place {
                DraftPlace::Lines(lines) => place_label(&lines.path, lines.start_line, lines.line),
                DraftPlace::Reply { .. } => tr(cx, text::reply),
            };
            let copied = draft.body.clone();
            let (moved, deleted) = (draft.id.clone(), draft.id.clone());
            not_sent_yet(theme)
                .px(px(14.0))
                .pt(px(12.0))
                .pb(px(6.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .font_family(theme.font_mono.clone())
                        .text_size(px(11.0))
                        .text_color(theme.text_faint)
                        .truncate()
                        .child(SensitiveText::new(short_location(&place))),
                )
                .child(div().child(SensitiveText::new(draft.body.clone())))
                .child(
                    div()
                        .ml(px(-ROW_PADDING))
                        .flex()
                        .gap(px(4.0))
                        .child(
                            button("move", &draft.id, tr(cx, text::move_to_summary)).on_click(
                                cx.listener(move |page, _, _, cx| {
                                    page.desk
                                        .update(cx, |desk, cx| desk.move_to_summary(&moved, cx));
                                }),
                            ),
                        )
                        .child(button("copy", &draft.id, tr(cx, text::copy)).on_click(
                            move |_, _, cx| {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                    copied.clone(),
                                ));
                            },
                        ))
                        .child(button("delete", &draft.id, tr(cx, text::delete)).on_click(
                            cx.listener(move |page, _, _, cx| {
                                page.desk.update(cx, |desk, cx| desk.discard(&deleted, cx));
                            }),
                        )),
                )
        });
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(widgets::inline_warning(
                theme,
                tr(cx, |l| text::misplaced_plural(l, count)),
            ))
            .children(rows)
            .into_any_element()
    }

    /// What was sent, and the way to it. The one thing to look at.
    fn sent_card(
        &self,
        verdict: ReviewVerdict,
        sent: &SentReview,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Tone { color, glyph, .. } = tone(verdict, theme);
        let (url, comments) = (sent.url.clone(), sent.comments as usize);
        let button = |id: &str, label: String| {
            small_button(id.to_owned(), label, theme)
                .h(px(34.0))
                .px(px(14.0))
                .rounded(px(10.0))
                .text_size(crate::typography::text_sm())
        };
        let seal = div()
            .size(px(SEAL_SIZE))
            .rounded_full()
            .bg(theme.tint(color))
            .flex()
            .items_center()
            .justify_center()
            .child(crate::icons::icon(glyph).size(px(30.0)).text_color(color));
        div()
            .debug_selector(|| "pr-review-sent".into())
            .flex_none()
            .px(px(PADDING))
            .pt(px(40.0))
            .pb(px(22.0))
            .text_size(crate::typography::text_sm())
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.0))
            .text_center()
            .child(crate::motion::settle_down("pr-review-seal", seal))
            .child(heading(tr(cx, |l| sent_label(l, verdict)), theme).mt(px(14.0)))
            .when(comments > 0, |el| {
                let label = tr(cx, |l| text::sent_count_plural(l, comments));
                el.child(div().text_color(theme.text_muted).child(label))
            })
            .child(
                div()
                    .mt(px(18.0))
                    .flex()
                    .gap(px(8.0))
                    .when(!url.is_empty(), |el| {
                        el.child(
                            button("pr-review-open-sent", tr(cx, text::open_on_github))
                                .bg(theme.ink(0.08))
                                .text_color(theme.text)
                                .on_click(move |_, _, cx| cx.open_url(&url)),
                        )
                    })
                    .child(
                        button("pr-review-again", tr(cx, text::write_another))
                            .debug_selector(|| "pr-review-again".into())
                            .on_click(cx.listener(|page, _, window, cx| {
                                page.review_panel.again = true;
                                let summary = page.desk.read(cx).summary().clone();
                                window.focus(&summary.read(cx).focus_handle(cx), cx);
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }

    /// Why something didn't reach GitHub, at the top of every tab.
    pub(super) fn review_notice(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let notice = self.desk.read(cx).notice()?;
        let label = tr(cx, |l| said(l, &notice));
        let dismiss = tr(cx, zuse_i18n::messages::common::close);
        Some(
            div()
                .debug_selector(|| "pr-review-notice".into())
                .flex_none()
                .flex()
                .items_start()
                .gap(px(8.0))
                .py(px(4.0))
                .child(widgets::inline_error(theme, label))
                .child(
                    glyph_button(
                        "pr-review-notice-dismiss".into(),
                        crate::icons::CLOSE,
                        dismiss,
                        theme,
                    )
                    .on_click(cx.listener(|page, _, _, cx| {
                        page.desk.update(cx, |desk, cx| desk.dismiss(cx));
                    })),
                )
                .into_any_element(),
        )
    }
}
