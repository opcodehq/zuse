//! Review threads in the conversation. Open ones stand on their own; outdated
//! and resolved ones wait behind one line that says how many there are.
use super::handoff::Handoff;
use super::parts::glyph_button;
use super::*;
use crate::markdown::{Block, InlineRun};
use zuse_protocol::{ChangeRequestReviewThread, ReviewThreadState};

impl PullRequestDetailPage {
    /// Where a thread stands, counting a press on Resolve or Reopen that
    /// GitHub hasn't shown yet.
    fn thread_state(&self, thread: &ChangeRequestReviewThread, cx: &App) -> ReviewThreadState {
        ReviewThreadState::of(self.is_resolved(thread, cx), thread.is_outdated)
    }

    pub(super) fn open_threads(&self, cx: &App) -> Vec<&ChangeRequestReviewThread> {
        let threads = self.detail.iter().flat_map(|d| &d.review_threads).flatten();
        threads
            .filter(|thread| self.thread_state(thread, cx) == ReviewThreadState::Open)
            .collect()
    }

    /// [`open_feedback_count`] with what was just resolved or reopened here.
    pub(super) fn open_feedback(&self, cx: &App) -> usize {
        match &self.detail {
            Some(detail) if detail.review_threads.is_none() => open_feedback_count(detail),
            _ => self.open_threads(cx).len(),
        }
    }

    /// Put every open thread on the chat's composer, while there are any.
    pub(super) fn add_open_button(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let open = self.open_threads(cx).len();
        let button = div()
            .id("pr-add-open-comments")
            .debug_selector(|| "pr-add-open-comments".into())
            .role(gpui::Role::Button)
            .tab_index(0)
            .mr(px(8.0))
            .flex()
            .items_center()
            .gap(px(5.0))
            .text_size(crate::typography::text_xs())
            .text_color(theme.text_muted)
            .cursor_pointer()
            .hover(|style| style.text_color(theme.text))
            .child(
                crate::icons::icon(crate::icons::PR_ADD_TO_CHAT)
                    .size(px(13.0))
                    .flex_none()
                    .text_color(theme.text_muted),
            )
            .child(tr(cx, |l| msg::review::add_open_plural(l, open)))
            .on_click(cx.listener(move |page, _, window, cx| {
                let label = tr(cx, |l| msg::review::open_comments_plural(l, open));
                page.stage_fix(Handoff::AddressFeedback, label, window, cx);
            }));
        (open > 0).then_some(button)
    }

    /// Threads posted together: the open ones, then one line for the rest. A
    /// thread being answered stays in sight whatever its state.
    pub(super) fn thread_list(
        &self,
        threads: &[usize],
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let known = self.detail.as_ref().and_then(|d| d.review_threads.as_ref());
        let known = known.map(Vec::as_slice).unwrap_or_default();
        let (mut shown, mut settled) = (Vec::new(), Vec::new());
        let (mut outdated, mut resolved) = (0, 0);
        for ix in threads.iter().copied().filter(|ix| *ix < known.len()) {
            let thread = &known[ix];
            let state = self.thread_state(thread, cx);
            let answering = self.desk.read(cx).reply_to(&thread.id).is_some();
            if state == ReviewThreadState::Open || answering {
                shown.push(ix);
                continue;
            }
            settled.push(ix);
            match state {
                ReviewThreadState::Resolved => resolved += 1,
                _ => outdated += 1,
            }
        }
        let list = div().min_w_0().flex().flex_col().gap(px(6.0)).children(
            shown
                .into_iter()
                .map(|ix| self.activity_thread(ix, theme, window, cx))
                .collect::<Vec<_>>(),
        );
        if settled.is_empty() {
            return list;
        }
        let first = threads[0];
        let key = (format!("settled-{}", known[first].id), true);
        let open = self.feedback_expanded.get(&key) == Some(&true);
        let mut counts = Vec::new();
        if outdated > 0 {
            counts.push(tr(cx, |l| msg::review::outdated_plural(l, outdated)));
        }
        if resolved > 0 {
            counts.push(tr(cx, |l| msg::review::resolved_plural(l, resolved)));
        }
        let line = div()
            .id(("pr-settled-threads", first))
            .debug_selector(move || format!("pr-settled-threads-{first}"))
            .role(gpui::Role::Button)
            .aria_expanded(open)
            .tab_index(0)
            .h(px(28.0))
            .px(px(10.0))
            .rounded(px(6.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .cursor_pointer()
            .text_size(crate::typography::text_xs())
            .text_color(theme.text_muted)
            .hover(|style| style.bg(theme.glass_hover()).text_color(theme.text))
            .child(
                crate::icons::icon(if outdated > 0 {
                    crate::icons::CLOCK_CIRCLE
                } else {
                    crate::icons::CHECK_CIRCLE
                })
                .size(px(14.0))
                .flex_none()
                .text_color(theme.text_muted),
            )
            .child(counts.join(" · "))
            .child(chevron(open, theme))
            .on_click(cx.listener(move |page, _, _, cx| {
                page.feedback_expanded.insert(key.clone(), !open);
                cx.notify();
            }));
        let list = list.child(line);
        if !open {
            return list;
        }
        list.children(
            settled
                .into_iter()
                .map(|ix| self.activity_thread(ix, theme, window, cx))
                .collect::<Vec<_>>(),
        )
    }

    /// An inline thread: one line with its author, state and place, which
    /// opens to the code it's about and the conversation. Open threads start
    /// open; a closed one can be added to the chat or resolved from its line.
    fn activity_thread(
        &self,
        ix: usize,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(detail) = self.detail.as_ref() else {
            return gpui::Empty.into_any_element();
        };
        let Some(thread) = detail.review_threads.iter().flatten().nth(ix) else {
            return gpui::Empty.into_any_element();
        };
        let Some(root) = thread.comments.first() else {
            return gpui::Empty.into_any_element();
        };
        let state = self.thread_state(thread, cx);
        let key = (
            if thread.id.is_empty() {
                format!("thread-{ix}")
            } else {
                format!("thread-{}", thread.id)
            },
            state == ReviewThreadState::Resolved,
        );
        let expanded = self
            .feedback_expanded
            .get(&key)
            .copied()
            .unwrap_or(state == ReviewThreadState::Open);
        let on_github = cards::is_draft_on_github(root);
        // Threads often share a line, so a folded one says what it's about.
        let gist = self.activity_bodies.get(thread_base(detail, ix));
        let gist = gist.filter(|_| !expanded).and_then(gist_of);
        // Open is what a thread is unless it says otherwise.
        let mark = match state {
            _ if on_github => Some(
                parts::draft_label(tr(cx, msg::review::draft_on_github), theme).into_any_element(),
            ),
            ReviewThreadState::Open => None,
            ReviewThreadState::Outdated => Some(
                crate::card::badge(
                    tr(cx, msg::review::outdated),
                    crate::icons::CLOCK_CIRCLE,
                    theme.text_muted,
                    theme,
                )
                .into_any_element(),
            ),
            ReviewThreadState::Resolved => Some(
                crate::card::badge(
                    tr(cx, msg::review::resolved),
                    crate::icons::CHECK_CIRCLE_FILLED,
                    theme.success,
                    theme,
                )
                .into_any_element(),
            ),
        };
        // Beside a mark and the buttons, a narrow page has no room for the time.
        let crowded = mark.is_some() && self.page_width.is_some_and(|width| width < NARROW_PAGE);
        let line = div()
            .min_w_0()
            .min_h(px(32.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(crate::pull_request_media::avatar_with_url(
                &root.author.login,
                root.author.avatar_url.as_deref(),
                format!("pr-thread-avatar-{ix}").into(),
                16.0,
                theme,
            ))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(root.author.login.clone()),
            )
            .when(!crowded, |el| {
                el.child(
                    div()
                        .flex_none()
                        .text_size(crate::typography::text_xs())
                        .text_color(theme.text_muted)
                        .child(activity_time(activity_time_of(root))),
                )
            })
            .children(mark)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(theme.font_mono.clone())
                    .text_size(px(11.0))
                    .text_color(theme.text_muted)
                    .child(SensitiveText::new(short_location(&thread_location(thread)))),
            )
            .when(!expanded && !on_github, |el| {
                el.children(self.quick_actions(ix, thread, theme, cx))
            })
            .child(chevron(expanded, theme));
        let header = div()
            .id(SharedString::from(format!("pr-thread-{ix}")))
            .debug_selector(move || format!("pr-thread-{ix}"))
            .role(gpui::Role::Button)
            .aria_expanded(expanded)
            .tab_index(0)
            .min_w_0()
            .px(px(6.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .hover(|style| style.bg(theme.glass_hover()))
            .child(line)
            .children(gist.map(|gist| {
                div()
                    .min_w_0()
                    .pl(px(24.0))
                    .pr(px(6.0))
                    .pb(px(6.0))
                    .truncate()
                    .text_color(theme.text_muted)
                    .child(SensitiveText::new(gist))
            }))
            .on_click(cx.listener(move |page, _, _, cx| {
                page.feedback_expanded.insert(key.clone(), !expanded);
                cx.notify();
            }));
        div()
            .min_w_0()
            .w_full()
            .p(px(4.0))
            .map(|el| crate::card::card_surface(el, theme))
            .flex()
            .flex_col()
            .child(header)
            .when(expanded, |el| {
                el.child(self.thread_body(ix, thread, root, theme, window, cx))
            })
            .into_any_element()
    }

    /// Add to chat, and Resolve or Reopen, for a thread that isn't unfolded.
    fn quick_actions(
        &self,
        ix: usize,
        thread: &ChangeRequestReviewThread,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::Stateful<gpui::Div>> {
        let resolved = self.is_resolved(thread, cx);
        let mut actions = Vec::new();
        if !resolved {
            let id = thread.id.clone();
            actions.push(
                glyph_button(
                    format!("pr-thread-add-{ix}"),
                    crate::icons::PR_ADD_TO_CHAT,
                    tr(cx, msg::projects::pr_pane_add_to_chat),
                    theme,
                )
                .debug_selector(move || format!("pr-thread-add-{ix}"))
                // The line under the button would unfold too.
                .on_click(cx.listener(move |page, _, window, cx| {
                    cx.stop_propagation();
                    page.address_thread(ix, &id, window, cx);
                })),
            );
        }
        if self.can_settle(thread, cx) {
            let (glyph, label) = if resolved {
                (crate::icons::REFRESH, tr(cx, msg::review::reopen))
            } else {
                (crate::icons::CHECK_CIRCLE, tr(cx, msg::review::resolve))
            };
            let id = thread.id.clone();
            actions.push(
                glyph_button(format!("pr-thread-settle-{ix}"), glyph, label, theme)
                    .debug_selector(move || format!("pr-thread-settle-{ix}"))
                    .on_click(cx.listener(move |page, _, _, cx| {
                        cx.stop_propagation();
                        page.settle(id.clone(), !resolved, cx);
                    })),
            );
        }
        actions
    }

    /// The code a thread is about, what was said, and what can be done.
    fn thread_body(
        &self,
        ix: usize,
        thread: &ChangeRequestReviewThread,
        root: &zuse_protocol::ChangeRequestComment,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let base = self.detail.as_ref().map_or(0, |d| thread_base(d, ix));
        let commented =
            placement::thread_lines(thread).map_or(1, |(start, end)| (end - start) as usize + 1);
        let hunk = crate::pull_request_review_hunk::review_hunk(&root.diff_hunk, commented, theme);
        div()
            .min_w_0()
            .pl(px(30.0))
            .pr(px(6.0))
            .pb(px(8.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .children(hunk.map(|hunk| {
                div()
                    .min_w_0()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(theme.border)
                    .overflow_hidden()
                    .child(hunk)
            }))
            .children(thread.comments.iter().enumerate().map(|(k, comment)| {
                let index = base + k;
                let content = if k == 0 {
                    // The header already names the first author.
                    self.activity_bodies
                        .get(index)
                        .filter(|_| !comment.body.trim().is_empty())
                        .map(|body| {
                            rich_text(
                                body,
                                format!("{}activity-{index}", self.selection_prefix),
                                &self.url,
                                theme,
                                window,
                                self.diagrams.clone(),
                                cx.weak_entity(),
                                false,
                            )
                        })
                        .unwrap_or_else(|| gpui::Empty.into_any_element())
                } else {
                    self.activity_message(index, true, theme, window, cx)
                };
                div()
                    .debug_selector(move || format!("pr-inline-thread-{index}"))
                    .min_w_0()
                    .child(content)
            }))
            .children(self.thread_actions(ix, thread, theme, cx))
    }
}

/// What a comment is about, in a line: its heading, else what it says in bold
/// (review bots put a severity line above that), else its first paragraph.
fn gist_of(body: &crate::markdown::BlockTree) -> Option<String> {
    fn said<'a>(runs: impl Iterator<Item = &'a InlineRun>) -> Option<String> {
        let text: String = runs.map(|run| run.text.as_str()).collect();
        Some(handoff::plain(&text)).filter(|text| !text.is_empty())
    }
    let mut first = None;
    for top in &body.blocks {
        let named = match &top.block {
            Block::Heading { runs, .. } => said(runs.iter()),
            Block::Paragraph { runs } => {
                first = first.or_else(|| said(runs.iter()));
                said(runs.iter().take_while(|run| run.style.bold))
            }
            _ => None,
        };
        if named.is_some() {
            return named;
        }
    }
    first
}

fn chevron(open: bool, theme: &Theme) -> impl IntoElement {
    crate::icons::icon(if open {
        crate::icons::ALT_ARROW_DOWN
    } else {
        crate::icons::ALT_ARROW_RIGHT
    })
    .size(px(11.0))
    .flex_none()
    .text_color(theme.text_muted)
}
