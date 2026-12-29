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

const SHEET_WIDTH: f32 = 400.0;
const SHEET_HEIGHT: f32 = 640.0;
/// Rows reach past the text on both sides, so their text lines up with
/// everything else.
const ROW_PADDING: f32 = 8.0;
const SEAL_SIZE: f32 = 64.0;

/// How a verdict looks wherever it is shown.
pub(super) struct Tone {
    pub color: gpui::Hsla,
    pub glyph: &'static str,
    /// Its name in element ids.
    id: &'static str,
}

pub(super) fn tone(verdict: ReviewVerdict, theme: &Theme) -> Tone {
    use crate::icons;
    let (color, glyph, id) = match verdict {
        ReviewVerdict::Comment => (theme.text, icons::CHAT_ROUND_LINE, "comment"),
        ReviewVerdict::Approve => (theme.success, icons::CHECK_CIRCLE_FILLED, "approve"),
        ReviewVerdict::RequestChanges => (theme.danger, icons::PEN_NEW_SQUARE, "request-changes"),
    };
    Tone { color, glyph, id }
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
        let finished = desk.finished(cx).filter(|_| !self.review_panel.again);
        let finished = finished.map(|(verdict, sent)| (verdict, sent.clone()));
        let body = match finished {
            Some((verdict, sent)) => self.sent_card(verdict, &sent, theme, cx),
            None => self.review_form(theme, cx),
        };
        let sheet = crate::popover::popover_card(theme)
            .id("pr-review-sheet")
            .debug_selector(|| "pr-review-sheet".into())
            .w(px(SHEET_WIDTH))
            .max_h(px(SHEET_HEIGHT))
            .overflow_y_scroll()
            .p(px(18.0))
            .rounded(px(18.0))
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
            .child(body);
        crate::popover::anchored_menu_above_end("pr-review-sheet", sheet.into_any_element(), None)
    }

    /// From the verdict to the button that sends it, with what stands in the way.
    fn review_form(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let desk = self.desk.read(cx);
        let Some(review) = desk.review() else {
            return gpui::Empty.into_any_element();
        };
        let started_on_github = review.started_on_github;
        let access = desk.access().cloned();
        let block = access.as_ref().and_then(|access| access.blocked);
        let verdict_block = access.as_ref().and_then(|access| access.verdict_blocked);
        let misplaced: Vec<ReviewDraft> = desk.misplaced().cloned().collect();
        let going = self.drafts_in_order(cx);
        let mut sheet = div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .text_size(crate::typography::text_sm())
            .child(heading(tr(cx, text::title), theme))
            .children(self.review_notice(theme, cx));
        if let Some(block) = block {
            let why = tr(cx, |l| blocked(l, block));
            sheet = sheet.child(widgets::inline_warning(theme, why));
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
            sheet = sheet
                .child(widgets::inline_warning(theme, label))
                .child(div().flex().ml(px(19.0)).mt(px(-6.0)).child(import));
        }
        if block.is_none() {
            let why = verdict_block.map(|block| small_text(tr(cx, |l| blocked(l, block)), theme));
            sheet = sheet
                .child(self.verdicts(verdict_block.is_some(), theme, cx))
                .children(why)
                .child(self.summary_field(theme, cx));
            if !going.is_empty() {
                sheet = sheet.child(self.going_comments(&going, theme, cx));
            }
        }
        if !misplaced.is_empty() {
            sheet = sheet.child(self.misplaced_comments(&misplaced, theme, cx));
        }
        if block.is_none() {
            let free = started_on_github.is_none();
            sheet = sheet.child(self.send_button(free, theme, cx));
        }
        sheet.into_any_element()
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
        field_box(&summary, 84.0, cx)
            .id("pr-review-summary")
            .debug_selector(|| "pr-review-summary".into())
            .px(px(14.0))
            .py(px(12.0))
            .rounded(px(RADIUS))
            .bg(theme.ink(0.05))
            .into_any_element()
    }

    /// The one button that sends the review, and under it where that goes, or
    /// what is still missing.
    fn send_button(&self, free: bool, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let desk = self.desk.read(cx);
        let verdict = desk.verdict();
        let written = !desk.summary().read(cx).text().trim().is_empty();
        let sendable = verdict == ReviewVerdict::Approve || written || !desk.ready(cx).is_empty();
        let sending = desk.is_sending(None);
        let ready = sendable && free && !desk.is_busy();
        let under = match desk.access() {
            None => tr(cx, text::checking),
            Some(_) if !sendable => tr(cx, text::nothing_yet),
            Some(access) => {
                let login = access.login.clone();
                tr(cx, |l| text::posts_as(l, login))
            }
        };
        let label = tr(cx, |l| match verdict {
            _ if sending => text::posting(l),
            ReviewVerdict::Comment => text::send(l),
            verdict => verdict_label(l, verdict),
        });
        let id = "pr-review-send".to_owned();
        let face = if sendable {
            main_button(id, label, ready || sending, theme)
        } else {
            small_button(id, label, theme)
                .bg(theme.ink(0.08))
                .cursor_default()
        };
        let spinner = sending.then(|| {
            crate::loaders::mini_glyph_spinner(
                "pr-review-sending",
                1.5,
                theme.loader_glyph(),
                cx.entity_id(),
                cx,
            )
        });
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                face.debug_selector(|| "pr-review-send".into())
                    .w_full()
                    .h(px(40.0))
                    .rounded(px(RADIUS))
                    .flex_row_reverse()
                    .justify_center()
                    .gap(px(8.0))
                    .text_size(crate::typography::text_md())
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .children(spinner)
                    .on_click(cx.listener(move |page, _, _, cx| {
                        if ready {
                            page.post(None, cx);
                        }
                    })),
            )
            .child(
                small_text(under, theme)
                    .text_center()
                    .text_color(theme.text_faint),
            )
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
            .my(px(-2.0))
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

    /// Comment, approve or request changes: one tile each.
    fn verdicts(&self, only_comment: bool, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let desk = self.desk.read(cx);
        let (picked, busy) = (desk.verdict(), desk.is_busy());
        let choices = [
            ReviewVerdict::Comment,
            ReviewVerdict::Approve,
            ReviewVerdict::RequestChanges,
        ];
        div().flex().gap(px(8.0)).children(choices.map(|verdict| {
            let Tone { color, glyph, id } = tone(verdict, theme);
            let on = picked == verdict;
            let off = busy || only_comment && verdict != ReviewVerdict::Comment;
            let id = SharedString::from(format!("pr-verdict-{id}"));
            let label = tr(cx, |l| verdict_label(l, verdict));
            div()
                .id(id.clone())
                .debug_selector(move || id.to_string())
                .role(gpui::Role::RadioButton)
                .aria_label(label.clone())
                .aria_selected(on)
                .flex_1()
                .min_w_0()
                .min_h(px(76.0))
                .px(px(6.0))
                .py(px(10.0))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .rounded(px(RADIUS))
                .border_1()
                .border_color(if on {
                    color.opacity(0.6)
                } else {
                    gpui::transparent_black()
                })
                .bg(if on {
                    color.opacity(0.12)
                } else {
                    theme.ink(0.05)
                })
                .text_size(crate::typography::text_xs())
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_center()
                .text_color(if on { theme.text } else { theme.text_muted })
                .child(
                    crate::icons::icon(glyph)
                        .size(px(20.0))
                        .flex_none()
                        .text_color(if on { color } else { theme.text_muted }),
                )
                .child(label)
                .when(off, |el| el.opacity(if on { 0.7 } else { 0.4 }))
                .when(!off, |el| {
                    el.tab_index(0)
                        .cursor_pointer()
                        .focus_visible(|style| style.border_color(theme.accent))
                        .when(!on, |el| el.hover(|style| style.bg(theme.ink(0.09))))
                        .on_click(cx.listener(move |page, event, window, cx| {
                            page.desk.update(cx, |desk, cx| desk.pick(verdict, cx));
                            // The next thing to do with the mouse is to write.
                            if matches!(event, gpui::ClickEvent::Mouse(_)) {
                                let summary = page.desk.read(cx).summary().clone();
                                window.focus(&summary.read(cx).focus_handle(cx), cx);
                            }
                        }))
                })
        }))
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
            .pt(px(22.0))
            .pb(px(4.0))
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
