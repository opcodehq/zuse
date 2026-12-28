//! The Review panel in the Code tab's toolbar: the summary, the verdict and
//! the button that sends the review, and what stands in the way of it. Also
//! the one line that says why something didn't reach GitHub.
use super::cards::{glyph_button, main_button, small_button, writing_box};
use super::*;
use crate::pull_request_review::ReviewNotice;
use zuse_i18n::Localizer;
use zuse_i18n::messages::review as text;
use zuse_protocol::pull_request_review::{
    DraftPlace, PullRequestReview, ReviewBlock, ReviewDraft, ReviewProblem, ReviewProblemKind,
    ReviewVerdict, SentReview,
};

const PANEL_WIDTH: f32 = 360.0;
/// Rows reach past the text on both sides, so their text lines up with
/// everything else.
const ROW_PADDING: f32 = 8.0;

/// Whether the panel is open, and where the press that closed it landed: the
/// same press on the button leaves it closed.
#[derive(Default)]
pub(super) struct ReviewPanel {
    open: bool,
    closed_at: Option<gpui::Point<gpui::Pixels>>,
}

impl ReviewPanel {
    pub(super) fn is_open(&self) -> bool {
        self.open
    }
}

fn blocked(l: &Localizer, block: ReviewBlock) -> String {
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

fn sent_label(l: &Localizer, sent: &SentReview) -> String {
    match sent.verdict {
        None => text::sent_one(l),
        Some(ReviewVerdict::Comment) => text::sent_comment(l),
        Some(ReviewVerdict::Approve) => text::sent_approve(l),
        Some(ReviewVerdict::RequestChanges) => text::sent_request_changes(l),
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

impl PullRequestDetailPage {
    /// The toolbar's Review button with the number of comments waiting, and
    /// the panel it opens.
    pub(super) fn review_button(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let desk = self.desk.read(cx);
        let review = desk.review()?.clone();
        let waiting = desk.ready(cx).len() + desk.misplaced().count();
        let open = self.review_panel.open;
        let panel = open.then(|| self.panel_body(&review, theme, cx));
        Some(
            div()
                .relative()
                .flex_none()
                .child(
                    small_button("pr-review".into(), tr(cx, text::button), theme)
                        .debug_selector(|| "pr-review".into())
                        .aria_expanded(open)
                        .bg(theme.glass_hover())
                        .text_color(theme.text)
                        .when(waiting > 0, |el| {
                            el.child(
                                div()
                                    .debug_selector(|| "pr-review-count".into())
                                    .px(px(6.0))
                                    .rounded_full()
                                    .bg(theme.tint(theme.warning))
                                    .text_color(theme.warning)
                                    .child(waiting.to_string()),
                            )
                        })
                        .on_click(cx.listener(|page, event: &gpui::ClickEvent, window, cx| {
                            let pressed_at = match event {
                                gpui::ClickEvent::Mouse(click) => click.down.position,
                                _ => event.position(),
                            };
                            let panel = &mut page.review_panel;
                            if panel.closed_at.take() != Some(pressed_at) {
                                panel.open = !panel.open;
                            }
                            // Ready to write, and Escape closes it.
                            if panel.open {
                                let summary = page.desk.read(cx).summary().clone();
                                window.focus(&summary.read(cx).focus_handle(cx), cx);
                            }
                            page.files_expanded = false;
                            page.commits_open = false;
                            cx.notify();
                        })),
                )
                .children(panel.map(|panel| {
                    gpui::deferred(
                        crate::popover::popover_card(theme)
                            .id("pr-review-panel")
                            .debug_selector(|| "pr-review-panel".into())
                            .absolute()
                            .top_full()
                            .right_0()
                            .mt(px(6.0))
                            .w(px(PANEL_WIDTH))
                            .max_h(px(600.0))
                            .overflow_y_scroll()
                            .p(px(16.0))
                            .bg(crate::popover::surface_bg(theme))
                            .occlude()
                            .on_mouse_down_out(cx.listener(
                                |page, event: &gpui::MouseDownEvent, _, cx| {
                                    page.review_panel = ReviewPanel {
                                        open: false,
                                        closed_at: Some(event.position),
                                    };
                                    cx.notify();
                                },
                            ))
                            .on_key_down(cx.listener(|page, event: &gpui::KeyDownEvent, _, cx| {
                                if event.keystroke.key == "escape" {
                                    page.review_panel.open = false;
                                    cx.stop_propagation();
                                    cx.notify();
                                }
                            }))
                            .child(panel),
                    )
                }))
                .into_any_element(),
        )
    }

    fn panel_body(
        &self,
        review: &PullRequestReview,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let desk = self.desk.read(cx);
        let access = desk.access().cloned();
        let misplaced: Vec<ReviewDraft> = desk.misplaced().cloned().collect();
        let mut panel = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .text_size(crate::typography::text_sm())
            .child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(tr(cx, text::title)),
            );
        if let Some(sent) = &review.sent {
            panel = panel.child(self.sent_line(sent, theme, cx));
        }
        panel = panel.children(self.review_notice(theme, cx));
        if let Some(block) = access.as_ref().and_then(|access| access.blocked) {
            panel = panel.child(widgets::inline_warning(
                theme,
                tr(cx, |l| blocked(l, block)),
            ));
        }
        if let Some(count) = review.started_on_github {
            let label = tr(cx, |l| text::started_on_github_plural(l, count));
            let import = small_button("pr-review-import".into(), tr(cx, text::import), theme)
                .debug_selector(|| "pr-review-import".into())
                .on_click(cx.listener(|page, _, _, cx| {
                    page.desk.update(cx, |desk, cx| desk.import(cx));
                }));
            panel = panel
                .child(widgets::inline_warning(theme, label))
                .child(div().flex().ml(px(11.0)).child(import));
        }
        if !misplaced.is_empty() {
            panel = panel.child(self.misplaced_comments(&misplaced, theme, cx));
        }
        if access.is_none_or(|access| access.blocked.is_none()) {
            panel = panel.child(self.review_form(review, theme, cx));
        }
        panel.into_any_element()
    }

    /// The summary, the verdict and the button that sends it all.
    fn review_form(
        &self,
        review: &PullRequestReview,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let desk = self.desk.read(cx);
        let verdict_blocked = desk.access().and_then(|access| access.verdict_blocked);
        let picked = if verdict_blocked.is_some() {
            ReviewVerdict::Comment
        } else {
            desk.verdict
        };
        let going = desk.ready(cx);
        let sending = desk.is_sending(None);
        let busy = desk.is_busy();
        let summary = desk.summary().clone();
        let who = match desk.access() {
            Some(access) => {
                let login = access.login.clone();
                tr(cx, |l| text::posts_as(l, login))
            }
            None => tr(cx, text::checking),
        };
        let written = !summary.read(cx).text().trim().is_empty();
        let sendable = picked == ReviewVerdict::Approve || written || !going.is_empty();
        let ready = sendable && !busy && review.started_on_github.is_none();
        let comments = if !going.is_empty() {
            Some(self.going_comments(&going, theme, cx))
        } else if review.sent.is_some() {
            // What was sent says enough.
            None
        } else {
            let hint = if sendable {
                text::no_comments
            } else {
                text::nothing_yet
            };
            Some(small_text(tr(cx, hint), theme).into_any_element())
        };
        let send = if sending {
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_color(theme.text_muted)
                .child(crate::loaders::mini_glyph_spinner(
                    "pr-review-sending",
                    1.5,
                    theme.loader_glyph(),
                    cx.entity_id(),
                    cx,
                ))
                .child(tr(cx, text::posting))
                .into_any_element()
        } else {
            let label = tr(cx, |l| match picked {
                ReviewVerdict::Comment => text::send(l),
                verdict => verdict_label(l, verdict),
            });
            main_button("pr-review-send".into(), label, ready, theme)
                .debug_selector(|| "pr-review-send".into())
                .on_click(cx.listener(move |page, _, _, cx| {
                    if ready {
                        page.desk.update(cx, |desk, _| desk.verdict = picked);
                        page.post(None, cx);
                    }
                }))
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .children(comments)
            .child(
                writing_box(&summary, 72.0, theme, cx)
                    .id("pr-review-summary")
                    .debug_selector(|| "pr-review-summary".into()),
            )
            .child(self.verdicts(picked, verdict_blocked.is_some(), theme, cx))
            .children(verdict_blocked.map(|block| small_text(tr(cx, |l| blocked(l, block)), theme)))
            .child(
                div()
                    .mt(px(4.0))
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(small_text(who, theme).flex_1().min_w_0())
                    .child(send),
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
            .max_h(px(168.0))
            .overflow_y_scroll()
            .mx(px(-ROW_PADDING))
            .my(px(-4.0))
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
                    .h(px(28.0))
                    .px(px(ROW_PADDING))
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .gap(px(16.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.glass_hover()))
                    .child(div().flex_1().min_w_0().truncate().child(first_line))
                    .child(
                        div()
                            .flex_none()
                            .max_w(gpui::relative(0.45))
                            .truncate()
                            .font_family(theme.font_mono.clone())
                            .text_size(px(11.0))
                            .text_color(theme.text_faint)
                            .child(place),
                    )
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.review_panel.open = false;
                        page.show_draft(&id, cx);
                        cx.notify();
                    }))
            }))
            .into_any_element()
    }

    /// Comment, approve or request changes.
    fn verdicts(
        &self,
        picked: ReviewVerdict,
        only_comment: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        use crate::icons;
        let choices = [
            (
                ReviewVerdict::Comment,
                "comment",
                icons::CHAT_ROUND_LINE,
                theme.text,
            ),
            (
                ReviewVerdict::Approve,
                "approve",
                icons::CHECK_CIRCLE_FILLED,
                theme.success,
            ),
            (
                ReviewVerdict::RequestChanges,
                "request-changes",
                icons::PEN_NEW_SQUARE,
                theme.warning,
            ),
        ];
        div()
            .mx(px(-ROW_PADDING))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .children(choices.map(|(verdict, name, glyph, color)| {
                let off = only_comment && verdict != ReviewVerdict::Comment;
                let on = picked == verdict;
                let id = SharedString::from(format!("pr-verdict-{name}"));
                div()
                    .id(id.clone())
                    .debug_selector(move || id.to_string())
                    .role(gpui::Role::RadioButton)
                    .aria_selected(on)
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .h(px(30.0))
                    .px(px(ROW_PADDING))
                    .rounded(px(6.0))
                    .text_color(if on { theme.text } else { theme.text_muted })
                    .when(on, |el| el.bg(crate::theme::card_selected_bg()))
                    .child(
                        icons::icon(glyph)
                            .size(px(15.0))
                            .flex_none()
                            .text_color(if on { color } else { theme.text_muted }),
                    )
                    .child(div().flex_1().child(tr(cx, |l| verdict_label(l, verdict))))
                    .when(on, |el| {
                        el.child(
                            icons::icon(icons::CHECK)
                                .size(px(13.0))
                                .flex_none()
                                .text_color(theme.text),
                        )
                    })
                    .when(off, |el| el.opacity(0.45))
                    .when(!off, |el| {
                        el.tab_index(0)
                            .cursor_pointer()
                            .when(!on, |el| el.hover(|style| style.bg(theme.glass_hover())))
                            .on_click(cx.listener(move |page, _, _, cx| {
                                page.desk.update(cx, |desk, cx| {
                                    desk.verdict = verdict;
                                    cx.notify();
                                });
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
            div()
                .px(px(14.0))
                .pt(px(12.0))
                .pb(px(6.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(theme.warning.opacity(0.35))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .font_family(theme.font_mono.clone())
                        .text_size(px(11.0))
                        .text_color(theme.text_faint)
                        .truncate()
                        .child(short_location(&place)),
                )
                .child(div().child(draft.body.clone()))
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

    /// What was sent last, with the way to it.
    fn sent_line(&self, sent: &SentReview, theme: &Theme, cx: &Context<Self>) -> AnyElement {
        let url = sent.url.clone();
        div()
            .debug_selector(|| "pr-review-sent".into())
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                crate::icons::icon(crate::icons::CHECK_CIRCLE_FILLED)
                    .size(px(14.0))
                    .text_color(theme.success),
            )
            .child(div().flex_1().child(tr(cx, |l| sent_label(l, sent))))
            .when(!url.is_empty(), |el| {
                let label = tr(cx, text::open_on_github);
                el.child(
                    small_button("pr-review-open-sent".into(), label, theme)
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                )
            })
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
