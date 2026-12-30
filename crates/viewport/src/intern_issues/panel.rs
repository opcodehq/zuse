//! The desktop Intern panel's Overview and Work pages. The browser's are
//! `Overview.tsx` and `Work.tsx` in `apps/web-solid/src/features/interns`.
use super::*;
use crate::intern_panel_parts::{self as parts, Progress};
use crate::palette::{action_fill, on_solid};

impl IssuePanel {
    /// The Overview under the Intern's stage: what needs the person and how
    /// far the work is, then what it is working on.
    pub(super) fn panel_overview(&self, cx: &mut Context<Self>) -> AnyElement {
        const SHOWN: usize = 5;
        let needs = overview_needs_you(&self.intern).len();
        let progress = Progress::of(&self.intern.issues);
        let open = open_issues(&self.intern.issues);
        let mut body = column().gap(px(20.));
        if needs == 0 && progress.total == 0 {
            body = body.child(self.start_tile(cx));
        } else {
            let mut work = column().gap(px(8.)).child(
                parts::heading("Working on")
                    .px(px(parts::OUTSET))
                    .child(self.new_task("overview-new-issue", cx)),
            );
            if open.is_empty() {
                work = work.child(parts::hint("No open work.").px(px(parts::OUTSET)));
            } else {
                let more = open.len().saturating_sub(SHOWN);
                work = work.child(
                    parts::card()
                        .children(
                            open.into_iter()
                                .take(SHOWN)
                                .map(|issue| self.work_row(issue, cx)),
                        )
                        .when(more > 0, |card| {
                            card.child(
                                parts::line("overview-all-issues")
                                    .aria_label(SharedString::from(format!("{more} more")))
                                    .child(
                                        parts::line_title(format!("{more} more"))
                                            .text_color(parts::quiet()),
                                    )
                                    .child(chevron("alt-arrow-right"))
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.show_work(false, cx)),
                                    ),
                            )
                        }),
                );
            }
            body = body.child(self.tiles(needs, progress, cx)).child(work);
        }
        let threads = self.loose_threads();
        if !threads.is_empty() {
            body = body.child(
                column()
                    .gap(px(8.))
                    .child(parts::heading("Threads").px(px(parts::OUTSET)))
                    .child(
                        parts::card().children(threads.into_iter().map(|id| self.thread(id, cx))),
                    ),
            );
        }
        body.into_any_element()
    }

    /// Live threads that no open issue tells about already.
    fn loose_threads(&self) -> Vec<&str> {
        ordered_intern_threads(
            self.intern.workers.iter().filter(|w| {
                let told = self
                    .intern
                    .issues
                    .iter()
                    .any(|i| !i.details.status.terminal() && i.threads.contains(&w.chat_id));
                !told
                    && overview_thread_shown(thread_dot(
                        &self.intern,
                        &w.chat_id,
                        self.thread_state(&w.chat_id),
                    ))
            }),
            |w| match self.thread_state(&w.chat_id) {
                ThreadState::Working => ThreadRank::Working,
                ThreadState::NeedsYou | ThreadState::Failed => ThreadRank::NeedsYou,
                _ => ThreadRank::Idle,
            },
        )
        .into_iter()
        .map(|w| w.chat_id.as_str())
        .collect()
    }

    fn thread(&self, id: &str, cx: &mut Context<Self>) -> Stateful<Div> {
        let mark = thread_dot(&self.intern, id, self.thread_state(id));
        let title = self.thread_title(id);
        let open = id.to_owned();
        parts::line(format!("overview-thread-{id}"))
            .aria_label(SharedString::from(title.clone()))
            .child(thread_mark_icon(format!("overview-thread-mark-{id}"), mark))
            .child(parts::line_title(SensitiveText::new(title)))
            .child(parts::line_note(mark.label()))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(IssueEvent::OpenThread(open.clone()))))
    }

    /// Open Work, on everything or only on what needs the person.
    fn show_work(&mut self, needs_you: bool, cx: &mut Context<Self>) {
        self.needs_you_only = needs_you;
        cx.emit(IssueEvent::ShowIssues);
        cx.notify();
    }

    fn new_task(&self, id: &'static str, cx: &mut Context<Self>) -> Stateful<Div> {
        parts::tool(id, "icons/plus.svg", "New task", false)
            .on_click(cx.listener(|this, _, w, cx| this.open(EditorKind::Create, w, cx)))
    }

    /// In place of the tiles while there is nothing to count.
    fn start_tile(&self, cx: &mut Context<Self>) -> Div {
        row()
            .gap(px(16.))
            .p(px(16.))
            .rounded(px(16.))
            .bg(parts::tile_fill())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .line_height(px(19.))
                    .text_color(parts::quiet())
                    .child(SensitiveText::new(format!(
                        "Ask in chat or add a task here, and follow it as {} works.",
                        self.intern.config.name
                    ))),
            )
            .child(
                parts::tool("empty-new-issue", "icons/plus.svg", "New task", true)
                    .on_click(cx.listener(|this, _, w, cx| this.open(EditorKind::Create, w, cx))),
            )
    }

    fn tiles(&self, needs: usize, progress: Progress, cx: &mut Context<Self>) -> Div {
        const HEIGHT: f32 = 148.;
        let ink = on_solid(action_fill());
        let waiting = needs > 0;
        let label = |text: &'static str| {
            div()
                .text_size(px(12.))
                .line_height(px(16.))
                .text_color(parts::quiet())
                .child(text)
        };
        let needs_tile = if waiting {
            parts::color_tile("overview-needs-you", action_fill(), ink)
        } else {
            parts::tile("overview-needs-you")
        }
        .h(px(HEIGHT))
        .px(px(16.))
        .py(px(14.))
        .aria_label(SharedString::from(format!("Needs you, {needs}")))
        .child(label("Needs you").when(waiting, |d| d.text_color(ink)))
        .child(
            parts::huge(needs.to_string(), 58., 56.)
                .absolute()
                .left(px(15.))
                .bottom(px(11.))
                .text_color(if waiting { ink } else { parts::faint() }),
        )
        .when(waiting, |d| {
            d.child(
                icon("arrow-right")
                    .size(px(18.))
                    .absolute()
                    .right(px(16.))
                    .bottom(px(20.))
                    .text_color(ink),
            )
        })
        .on_click(cx.listener(move |this, _, _, cx| this.show_work(waiting, cx)));
        let done_tile = parts::tile("overview-done")
            .h(px(HEIGHT))
            .px(px(16.))
            .py(px(14.))
            .aria_label(SharedString::from(format!(
                "Done, {} of {}",
                progress.done, progress.total
            )))
            .child(label("Done"))
            .child(
                parts::count(
                    progress.done,
                    Some(format!("/{}", progress.total)),
                    58.,
                    56.,
                )
                .mt(px(10.)),
            )
            .child(
                div()
                    .absolute()
                    .left(px(16.))
                    .right(px(16.))
                    .bottom(px(16.))
                    .child(parts::segments(progress)),
            )
            .on_click(cx.listener(|this, _, _, cx| this.show_work(false, cx)));
        row().gap(px(parts::GAP)).child(needs_tile).child(done_tile)
    }

    /// Work: how much is done, then everything under its board status.
    pub(super) fn panel_work(&self, cx: &mut Context<Self>) -> AnyElement {
        let mine = self.needs_you_only;
        let needs = overview_needs_you(&self.intern).len();
        let progress = Progress::of(&self.intern.issues);
        let number = if mine {
            parts::count(needs, Some(" waiting for you".into()), 44., 44.)
        } else {
            parts::count(
                progress.done,
                Some(format!("/{} done", progress.total)),
                44.,
                44.,
            )
        };
        let mut body = column()
            .gap(px(14.))
            .child(
                row()
                    .items_end()
                    .justify_between()
                    .gap(px(8.))
                    .pt(px(4.))
                    .child(number.min_w_0().overflow_hidden())
                    .child(
                        parts::tools()
                            .pb(px(6.))
                            .child(
                                parts::tool(
                                    "issues-search",
                                    "icons/magnifer.svg",
                                    "Search work",
                                    self.searching,
                                )
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_search(cx))),
                            )
                            .child(
                                parts::tool(
                                    "issues-needs-you",
                                    "icons/tuning.svg",
                                    "Only what needs you",
                                    mine,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.needs_you_only = !this.needs_you_only;
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(self.new_task("issues-create", cx)),
                    ),
            )
            .when(!mine && progress.total > 0, |d| {
                d.child(parts::segments(progress))
            });
        let search = self.search.as_ref().filter(|_| self.searching);
        if let Some(search) = search {
            body = body.child(
                row()
                    .h(px(36.))
                    .px(px(12.))
                    .gap(px(8.))
                    .rounded(px(10.))
                    .bg(parts::tile_fill())
                    .child(icon("magnifer").size(px(14.)).text_color(parts::quiet()))
                    .child(div().flex_1().min_w_0().child(search.clone()))
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                        if event.keystroke.key == "escape" {
                            cx.stop_propagation();
                            this.toggle_search(cx);
                        }
                    })),
            );
        }
        let empty = if mine {
            (needs == 0).then_some((
                "Nothing needs you right now",
                "When the Intern needs a decision, it hands the issue to you here.",
            ))
        } else {
            (self.intern.issues.is_empty() && needs == 0).then_some((
                "No tasks yet",
                "Ask in chat or add a task here. You can follow each outcome as work progresses.",
            ))
        };
        if let Some((title, text)) = empty {
            return body
                .child(
                    column()
                        .items_center()
                        .gap(px(8.))
                        .px(px(24.))
                        .py(px(56.))
                        .child(div().font_weight(FontWeight::MEDIUM).child(title))
                        .child(
                            div()
                                .max_w(px(280.))
                                .text_center()
                                .text_size(px(12.5))
                                .line_height(px(18.))
                                .text_color(parts::quiet())
                                .child(text),
                        ),
                )
                .into_any_element();
        }
        let typed = search.map(|i| i.read(cx).value(cx)).unwrap_or_default();
        let query = typed.trim().to_lowercase();
        let mut groups = column().gap(px(4.));
        let mut found = false;
        for status in InternIssueStatus::BOARD {
            let waiting = status == InternIssueStatus::NeedsYou;
            if mine && !waiting {
                continue;
            }
            let issues: Vec<_> = with_status(&self.intern.issues, status)
                .into_iter()
                .filter(|i| self.matches_query(i, &query))
                .collect();
            let decisions: Vec<_> = self
                .intern
                .decisions
                .iter()
                .filter(|d| {
                    waiting && d.answer.is_none() && d.question.to_lowercase().contains(&query)
                })
                .collect();
            let count = issues.len() + decisions.len();
            // Done and Canceled keep a header so finished work stays findable.
            if count == 0 && (!status.terminal() || !query.is_empty()) {
                continue;
            }
            found = true;
            // A search looks inside folded groups too.
            let closed = query.is_empty() && self.collapsed.contains(status.label());
            groups = groups.child(self.group_heading(status, count, closed, cx));
            if !closed && count > 0 {
                groups = groups.child(
                    parts::card()
                        .children(issues.into_iter().map(|issue| self.work_row(issue, cx)))
                        .children(decisions.into_iter().map(|d| self.decision_row(d, cx))),
                );
            }
        }
        if !found {
            groups = groups.child(parts::hint(format!("No work matches “{typed}”.")));
        }
        body.child(groups).into_any_element()
    }

    fn toggle_search(&mut self, cx: &mut Context<Self>) {
        self.searching = !self.searching;
        if let Some(input) = &self.search {
            let open = self.searching;
            input.update(cx, |input, cx| {
                if open {
                    input.focus(cx);
                } else {
                    input.set_value(String::new(), cx);
                }
            });
        }
        cx.notify();
    }

    fn group_heading(
        &self,
        status: InternIssueStatus,
        count: usize,
        closed: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let key = status.label();
        row()
            .id(SharedString::from(format!("issue-group-{key}")))
            .debug_selector(move || format!("issue-group-{key}"))
            .role(Role::Button)
            .tab_index(0)
            .aria_label(SharedString::from(format!("{key} {count}")))
            .aria_expanded(!closed)
            .w_full()
            .h(px(34.))
            .px(px(parts::INSET))
            .gap(px(10.))
            .rounded(px(10.))
            .cursor_pointer()
            .text_color(parts::quiet())
            .hover(|d| d.text_color(parts::strong()))
            .focus_visible(|d| d.bg(parts::row_hover()))
            .child(status_icon(status))
            .child(key)
            .child(
                div()
                    .flex_1()
                    .text_color(parts::faint())
                    .child(count.to_string()),
            )
            .child(chevron(if closed {
                "alt-arrow-right"
            } else {
                "alt-arrow-down"
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.collapsed.remove(key) {
                    this.collapsed.insert(key.to_owned());
                }
                cx.notify();
            }))
    }

    /// A status, a title and an age, plus only what is out of the ordinary.
    fn work_row(&self, issue: &InternIssue, cx: &mut Context<Self>) -> Stateful<Div> {
        let id = issue.id.clone();
        let details = &issue.details;
        // Its thread waits for a slot: show Queued, not a running status.
        let queued = self.intern.issue_queued_worker(issue).is_some();
        let failed = !queued
            && !details.status.terminal()
            && issue.threads.iter().any(|thread| {
                thread_dot(&self.intern, thread, self.thread_state(thread)) == ThreadMark::Failed
            });
        let raised = matches!(
            details.priority,
            InternIssuePriority::Urgent | InternIssuePriority::High
        );
        // Work the Intern or its threads hold is the usual case.
        let yours = matches!(details.current_owner(), Some(InternIssueOwner::User));
        parts::line(format!("issue-row-{id}"))
            .aria_label(SharedString::from(format!(
                "{} {}",
                issue.code(),
                details.title
            )))
            .child(status_icon(if queued {
                InternIssueStatus::Todo
            } else {
                details.status
            }))
            .child(parts::line_title(SensitiveText::new(details.title.clone())))
            .when(queued, |d| d.child(parts::line_note("Queued")))
            .when(failed, |d| {
                d.child(
                    parts::line_note(ThreadMark::Failed.label())
                        .text_color(rgb(status_color(InternIssueStatus::Blocked))),
                )
            })
            .when(raised, |d| d.child(priority_icon(details.priority)))
            .when_some(issue.pull_requests.first(), |d, pr| {
                d.child(
                    parts::line_note(icon("git-lane-pr").size(px(12.)).text_color(parts::faint()))
                        .flex()
                        .items_center()
                        .gap(px(3.))
                        .child(format!("#{}", pr.url.rsplit('/').next().unwrap_or(""))),
                )
            })
            .when(yours, |d| d.child(parts::line_note("You")))
            .child(parts::line_age(short_time(issue.updated_at)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.selected = Some(id.clone());
                this.editor = None;
                this.menu = None;
                cx.notify();
            }))
    }

    /// A question the Intern asked. The host opens its answer form.
    fn decision_row(&self, decision: &InternDecision, cx: &mut Context<Self>) -> Stateful<Div> {
        let id = decision.id.clone();
        parts::line(format!("decision-row-{id}"))
            .aria_label(SharedString::from(decision.question.clone()))
            .child(status_icon(InternIssueStatus::NeedsYou))
            .child(parts::line_title(SensitiveText::new(
                decision.question.clone(),
            )))
            .child(parts::line_note("Question"))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(IssueEvent::OpenDecision(id.clone()))))
    }
}

fn chevron(glyph: &'static str) -> Svg {
    icon(glyph).size(px(11.)).text_color(parts::faint())
}
