//! The comparison of a run group: each candidate's status, cost, changes and
//! last message, and the choice between them. It stands in for the thread
//! row's conversation while the group is open.
use super::*;
use crate::run_groups::{elapsed_ms, still_working};
use crate::settings::widgets;
use zuse_protocol::run_groups::{
    ResolveRunGroup, RunGroup, RunGroupMember, RunGroupResolved, RunGroupStatus, candidates,
};

/// How tall a candidate's last message grows before it scrolls.
const MESSAGE_MAX_HEIGHT: f32 = 160.;

/// The tab and heading of a candidate: its model.
fn candidate_name(member: &RunGroupMember) -> String {
    match &member.config.model {
        Some(model) => crate::pickers::model_name(model),
        None => crate::pickers::harness_display_name(crate::pickers::chat_provider(&member.config))
            .to_owned(),
    }
}

fn status_label(status: RunGroupStatus, cx: &App) -> String {
    tr(
        cx,
        match status {
            RunGroupStatus::Running => msg::native::run_group_status_running,
            RunGroupStatus::NeedsInput => msg::native::run_group_status_needs_input,
            RunGroupStatus::Finished => msg::native::run_group_status_finished,
            RunGroupStatus::Failed => msg::native::run_group_status_failed,
            RunGroupStatus::Stopped => msg::native::run_group_status_stopped,
        },
    )
}

fn cost_label(usd: f64) -> String {
    if usd > 0. && usd < 0.01 {
        "<$0.01".to_owned()
    } else {
        format!("${usd:.2}")
    }
}

impl ChatSurface {
    /// The open group the chat in front is a candidate of.
    pub(super) fn front_run_group<'a>(&self, cx: &'a App) -> Option<&'a RunGroup> {
        let state = self.source().read(cx);
        state.run_groups.of(state.selected_chat.as_deref()?)
    }

    /// The group whose comparison stands in for the conversation.
    pub(super) fn compared_run_group<'a>(&self, cx: &'a App) -> Option<&'a RunGroup> {
        let state = self.source().read(cx);
        state.run_groups.compared(state.selected_chat.as_deref())
    }

    /// The candidates that hold a tab, in the order they were picked, with
    /// their tab titles. Empty outside an open group.
    pub(super) fn candidate_tabs(&self, cx: &App) -> Vec<(String, SharedString)> {
        let Some(group) = self.front_run_group(cx) else {
            return Vec::new();
        };
        candidates(group, &self.source().read(cx).chats)
            .filter(|(_, chat)| !chat.archived)
            .map(|(member, chat)| (chat.id.clone(), candidate_name(member).into()))
            .collect()
    }

    /// Bring the comparison of the group in front forward.
    pub(super) fn open_comparison(&mut self, cx: &mut Context<Self>) {
        let Some(lead) = self.front_run_group(cx).map(|group| group.lead.clone()) else {
            return;
        };
        self.source().client(cx).update(cx, |state, cx| {
            state.run_groups.close_candidate();
            cx.notify();
        });
        self.activate_main_tab(None, cx);
        self.open_chat(lead, cx);
    }

    /// Open one candidate's own chat.
    pub(super) fn open_candidate(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        self.source().client(cx).update(cx, |state, cx| {
            state.run_groups.open_candidate(chat_id);
            cx.notify();
        });
        self.open_chat(chat_id.to_owned(), cx);
    }

    /// Open one candidate's chat with everything it changed beside it.
    fn open_candidate_changes(
        &mut self,
        chat_id: &str,
        base: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_candidate(chat_id, cx);
        self.follow_selection(cx);
        self.open_review_tab(window, cx);
        let review = self
            .review_surface(cx)
            .and_then(|id| self.chat.diffs.get(&id).cloned());
        if let Some(review) = review {
            review.update(cx, |changes, cx| changes.review_against(base, cx));
        }
    }

    /// Keep one candidate, or none. Asks first when that stops agents.
    fn keep_candidate(&mut self, group: &str, winner: Option<String>, cx: &mut Context<Self>) {
        let asks = self
            .source()
            .read(cx)
            .run_groups
            .rows
            .iter()
            .find(|row| row.id == group)
            .is_some_and(|row| still_working(row, winner.as_deref()) > 0);
        if asks {
            let asking = (group.to_owned(), winner);
            self.source().client(cx).update(cx, |state, cx| {
                state.run_groups.asking = Some(asking);
                cx.notify();
            });
            // The window draws the dialog.
            self.defer_root(cx, |_, cx| cx.notify());
        } else {
            self.choose_candidate(group.to_owned(), winner, cx);
        }
    }

    fn choose_candidate(&mut self, group: String, winner: Option<String>, cx: &mut Context<Self>) {
        let state = self.source().client(cx);
        let Some(engine) = state.read(cx).engine().cloned() else {
            return;
        };
        let begun = state.update(cx, |state, cx| {
            state.run_groups.asking = None;
            cx.notify();
            state.run_groups.choosing.is_none() && {
                state.run_groups.choosing = Some(group.clone());
                true
            }
        });
        if !begun {
            return;
        }
        cx.spawn(async move |this, cx| {
            let request = ResolveRunGroup {
                group_id: group,
                winner: winner.clone(),
            };
            let result = async {
                let params = serde_json::to_value(&request).map_err(|error| error.to_string())?;
                let reply = engine
                    .client()
                    .call(methods::RESOLVE_RUN_GROUP, params)
                    .await
                    .map_err(|error| error.to_string())?;
                serde_json::from_value::<RunGroupResolved>(reply).map_err(|error| error.to_string())
            }
            .await;
            let _ = this.update(cx, |this, cx| {
                let selected = state.update(cx, |state, cx| {
                    state.run_groups.choosing = None;
                    cx.notify();
                    state.selected_chat.clone()
                });
                match result {
                    Ok(resolved) => this.candidate_chosen(resolved, winner, selected, cx),
                    Err(error) => {
                        let notice = tr(cx, |l| {
                            msg::native::run_group_choose_failed(l, error.as_str())
                        });
                        crate::toast::error(cx, notice);
                    }
                }
            });
        })
        .detach();
    }

    fn candidate_chosen(
        &mut self,
        resolved: RunGroupResolved,
        winner: Option<String>,
        selected: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let left = resolved.not_archived.len();
        if let Some(first) = resolved.not_archived.first() {
            let error = first.error.as_str();
            let notice = tr(cx, |l| {
                msg::native::run_group_not_archived_plural(l, left, error)
            });
            crate::toast::error(cx, notice);
        } else {
            let archived = candidates(&resolved.group, &self.source().read(cx).chats)
                .filter(|(member, _)| Some(&member.chat_id) != winner.as_ref())
                .count();
            let notice = tr(cx, |l| msg::native::run_group_archived_plural(l, archived));
            crate::toast::success(cx, notice);
        }
        // The kept chat is the thread now; keeping none leaves the thread.
        match winner {
            Some(winner) => self.open_chat(winner, cx),
            None if selected.is_some_and(|id| resolved.group.member(&id).is_some()) => {
                self.open_new_session(None, cx)
            }
            None => {}
        }
    }

    pub(super) fn render_run_group(
        &mut self,
        group: &RunGroup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::of(cx).clone();
        let busy = self.source().read(cx).run_groups.choosing.is_some();
        let members: Vec<_> = candidates(group, &self.source().read(cx).chats)
            .map(|(member, chat)| (member.clone(), chat.archived))
            .collect();
        let keep_none = {
            let group = group.id.clone();
            widgets::text_action(
                &theme,
                widgets::ActionTone::Quiet,
                tr(cx, msg::native::run_group_keep_none),
            )
            .id("run-group-keep-none")
            .role(gpui::Role::Button)
            .flex_none()
            .when(busy, |el| el.opacity(0.5))
            .when(!busy, |el| {
                el.on_click(
                    cx.listener(move |this, _, _, cx| this.keep_candidate(&group, None, cx)),
                )
            })
        };
        let cards: Vec<AnyElement> = members
            .iter()
            .map(|(member, archived)| {
                self.render_candidate(group, member, *archived, busy, &theme, window, cx)
            })
            .collect();
        div()
            .id("run-group")
            .debug_selector(|| "run-group".into())
            .flex_1()
            .min_w_0()
            .h_full()
            .pt(px(Theme::SESSION_TITLEBAR_HEIGHT))
            .child(
                div()
                    .id("run-group-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .px(px(24.))
                    .pt(px(16.))
                    .pb(px(24.))
                    .child(
                        div()
                            .mx_auto()
                            .w_full()
                            .max_w(px(self.chrome.settings.transcript_width))
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(
                                div()
                                    .mb(px(4.))
                                    .flex()
                                    .items_start()
                                    .gap(px(12.))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .pt(px(3.))
                                            .line_clamp(3)
                                            .text_size(crate::typography::text_md())
                                            .text_color(theme.text)
                                            .child(SharedString::from(group.prompt.clone())),
                                    )
                                    .child(keep_none),
                            )
                            .children(cards),
                    ),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_candidate(
        &self,
        group: &RunGroup,
        member: &RunGroupMember,
        archived: bool,
        busy: bool,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = member.chat_id.clone();
        let running = member.status == RunGroupStatus::Running;
        let (elapsed, message) = {
            let state = self.source().read(cx);
            let since = running
                .then(|| {
                    state
                        .session_for(&id)
                        .and_then(|session| session.started_at)
                })
                .flatten();
            (
                elapsed_ms(member.duration_ms, since, Utc::now()),
                state.run_groups.message(&id).filter(|_| !running),
            )
        };
        let facts = [
            Some(status_label(member.status, cx)),
            (elapsed >= 1_000).then(|| transcript::format_elapsed(elapsed / 1_000)),
            member.cost_usd.map(cost_label),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        let tone = match member.status {
            RunGroupStatus::NeedsInput => theme.warning,
            RunGroupStatus::Failed => theme.danger,
            _ => theme.text_muted,
        };
        let (mark, tint) = crate::pickers::agent_brand_icon(
            crate::pickers::chat_provider(&member.config),
            member.config.model.as_deref(),
        );
        let heading = div()
            .min_h(px(24.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(icons::brand_icon(
                mark,
                16.,
                tint.unwrap_or(theme.text_muted),
            ))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::typography::text_md())
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(candidate_name(member)),
            )
            .when_some(member.config.reasoning, |el, level| {
                el.child(
                    div()
                        .flex_none()
                        .text_size(crate::typography::text_sm())
                        .text_color(theme.text_muted)
                        .child(crate::pickers::reasoning_label(level)),
                )
            })
            .child(div().flex_1())
            .when(running, |el| {
                el.child(crate::loaders::mini_glyph_spinner(
                    format!("run-group-working-{id}"),
                    2.0,
                    theme.loader_glyph(),
                    cx.entity_id(),
                    cx,
                ))
            })
            .child(
                div()
                    .flex_none()
                    .text_size(crate::typography::text_sm())
                    .text_color(tone)
                    .child(facts),
            );
        let error = member
            .error
            .clone()
            .filter(|_| member.status == RunGroupStatus::Failed)
            .map(|error| {
                div()
                    .text_size(crate::typography::text_sm())
                    .text_color(theme.danger)
                    .child(SharedString::from(error))
            });
        let message = message.map(|tree| {
            let options = crate::markdown::render::RenderOptions::settled(
                format!("run-group-message-{id}").into(),
            );
            div()
                .id(SharedString::from(format!("run-group-message-{id}")))
                .max_h(px(MESSAGE_MAX_HEIGHT))
                .overflow_y_scroll()
                .child(crate::markdown::render::render_tree(
                    &tree,
                    &options,
                    theme,
                    window,
                    &|_| None,
                ))
        });
        let changes = member.changes.map(|changes| {
            let label = if changes.files == 0 {
                tr(cx, msg::native::run_group_no_changes)
            } else {
                tr(cx, |l| {
                    msg::native::run_group_files_plural(l, changes.files as usize)
                })
            };
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(crate::typography::text_sm())
                .text_color(theme.text_muted)
                .child(label)
                .when(changes.additions > 0, |el| {
                    el.child(
                        div()
                            .text_color(theme.success)
                            .child(format!("+{}", changes.additions)),
                    )
                })
                .when(changes.deletions > 0, |el| {
                    el.child(
                        div()
                            .text_color(theme.danger)
                            .child(format!("\u{2212}{}", changes.deletions)),
                    )
                })
        });
        let action = |key: &str, tone, label: String, on: bool| {
            widgets::text_action(theme, tone, label)
                .id(SharedString::from(format!("run-group-{key}-{id}")))
                .role(gpui::Role::Button)
                .flex_none()
                .when(!on, |el| el.opacity(0.5))
        };
        let has_changes = member.changes.is_some_and(|changes| changes.files > 0);
        let can_keep = !busy && !archived;
        let open = action(
            "open",
            widgets::ActionTone::Quiet,
            tr(cx, msg::native::run_group_open_chat),
            true,
        )
        .on_click({
            let id = id.clone();
            cx.listener(move |this, _, _, cx| this.open_candidate(&id, cx))
        });
        let view = action(
            "changes",
            widgets::ActionTone::Quiet,
            tr(cx, msg::native::run_group_view_changes),
            has_changes,
        )
        .when(has_changes, |el| {
            let (id, base) = (id.clone(), group.base.clone());
            el.on_click(cx.listener(move |this, _, window, cx| {
                this.open_candidate_changes(&id, base.clone(), window, cx)
            }))
        });
        let keep =
            action(
                "keep",
                widgets::ActionTone::Filled,
                tr(
                    cx,
                    if archived {
                        msg::native::run_group_archived
                    } else {
                        msg::native::run_group_keep_this
                    },
                ),
                can_keep,
            )
            .when(can_keep, |el| {
                let (group, id) = (group.id.clone(), id.clone());
                el.on_click(cx.listener(move |this, _, _, cx| {
                    this.keep_candidate(&group, Some(id.clone()), cx)
                }))
            });
        widgets::section_card(theme)
            .mt(px(0.))
            .p(px(12.))
            .gap(px(8.))
            .debug_selector({
                let id = id.clone();
                move || format!("run-group-candidate-{id}")
            })
            .child(heading)
            .children(error)
            .children(message)
            .child(
                div()
                    .min_h(px(24.))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .children(changes)
                    .child(div().flex_1())
                    .child(open)
                    .child(view)
                    .child(keep),
            )
            .into_any_element()
    }
}

impl Shell {
    /// Asked before a choice that stops agents still working.
    pub(super) fn render_run_group_dialog(
        &mut self,
        viewport: gpui::Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = self.front_source(cx).client(cx);
        let groups = &state.read(cx).run_groups;
        let (group, winner) = groups.asking.clone()?;
        // The group may have closed on another client meanwhile.
        let row = groups
            .rows
            .iter()
            .find(|row| row.id == group && row.is_open())?;
        let working = still_working(row, winner.as_deref());
        let theme = Theme::of(cx).for_popup();
        let (title, action) = if winner.is_some() {
            (
                tr(cx, msg::native::run_group_keep_this_title),
                tr(cx, msg::native::run_group_keep_this),
            )
        } else {
            (
                tr(cx, msg::native::run_group_keep_none_title),
                tr(cx, msg::native::run_group_keep_none),
            )
        };
        let body = tr(cx, |l| {
            msg::native::run_group_still_working_plural(l, working)
        });
        let card = popover::dialog_card(&theme)
            .id("run-group-dialog-card")
            .role(gpui::Role::Dialog)
            .aria_label(SharedString::from(title.clone()))
            .child(popover::dialog_title(&theme, &title))
            .child(div().mt(px(6.0)).child(popover::dialog_body(&theme, body)))
            .child(
                popover::dialog_footer(&theme)
                    .child(
                        popover::btn_ghost(
                            &theme,
                            &tr(cx, msg::settings::organizations_cancel),
                            "run-group-cancel",
                        )
                        .id("run-group-cancel")
                        .on_click(cx.listener(move |_, _, _, cx| {
                            state.update(cx, |state, cx| {
                                state.run_groups.asking = None;
                                cx.notify();
                            });
                            cx.notify();
                        })),
                    )
                    .child(
                        popover::btn_primary(&theme, &action)
                            .id("run-group-confirm")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let (group, winner) = (group.clone(), winner.clone());
                                this.with_chat(cx, |chat, cx| {
                                    chat.choose_candidate(group, winner, cx)
                                });
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element();
        Some(popover::modal("run-group-dialog", viewport, card))
    }
}
