//! The comparison of a run group: each candidate's status, cost, changes and
//! last message, and the choice between them. It stands in for the thread
//! row's conversation while the group is open.
use super::*;
use crate::run_groups::{candidate_name, elapsed_ms, still_working};
use crate::settings::widgets;
use zuse_protocol::run_groups::{
    ReopenRunGroup, ResolveRunGroup, RunGroup, RunGroupMember, RunGroupResolved, RunGroupStatus,
    candidates,
};

/// How tall a candidate's last message grows before it scrolls.
const MESSAGE_MAX_HEIGHT: f32 = 160.;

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

    /// Panels belong to one chat: showing one from the comparison goes to the
    /// first candidate's. True when it left the comparison.
    pub(super) fn leave_comparison(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(lead) = self.compared_run_group(cx).map(|group| group.lead.clone()) else {
            return false;
        };
        self.open_candidate(&lead, cx);
        true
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
            let (computer, group) = (self.computer_key(), group.to_owned());
            self.defer_root(cx, move |shell, cx| {
                if let Some(on) = shell.row_computer(&computer, cx) {
                    shell.choose_candidate(&on, group, winner, cx);
                }
            });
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
            member.cost_usd.map(|cost| agent_usage::amount(Some(cost))),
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
                    .child(view)
                    .child(keep),
            )
            .into_any_element()
    }
}

impl Shell {
    /// Keep one candidate, or none, and archive the rest, with an Undo.
    pub(super) fn choose_candidate(
        &mut self,
        on: &RowComputer,
        group: String,
        winner: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let state = on.source.client(cx);
        let Some(engine) = state.read(cx).engine().cloned() else {
            self.show_notice(crate::toast::ToastKind::Error, "Engine not connected", cx);
            return;
        };
        let begun = state.update(cx, |state, cx| {
            state.run_groups.asking = None;
            cx.notify();
            state.run_groups.choosing.is_none() && {
                state.run_groups.choosing = Some((group.clone(), winner.clone()));
                true
            }
        });
        if !begun {
            return;
        }
        // Stopping the others takes a moment, so what is kept opens at once:
        // the kept chat is the thread now, and keeping none leaves the thread.
        if self.front_key(cx) == on.key {
            self.with_chat(cx, |chat, cx| {
                let in_front = chat.front_run_group(cx).is_some_and(|row| row.id == group);
                match &winner {
                    Some(winner) => chat.open_candidate(winner, cx),
                    None if in_front => chat.open_new_session(None, cx),
                    None => {}
                }
            });
        }
        let on = on.clone();
        cx.spawn(async move |this, cx| {
            let request = ResolveRunGroup {
                group_id: group,
                winner: winner.clone(),
            };
            let result = engine
                .client()
                .call_as::<RunGroupResolved>(methods::RESOLVE_RUN_GROUP, serde_json::json!(request))
                .await;
            let _ = this.update(cx, |this, cx| {
                state.update(cx, |state, cx| {
                    state.run_groups.choosing = None;
                    cx.notify();
                });
                match result {
                    Ok(resolved) => this.candidate_chosen(&on, resolved, winner, cx),
                    Err(error) => {
                        let error = error.to_string();
                        let model = winner
                            .as_deref()
                            .and_then(|id| state.read(cx).run_groups.candidate_model(id));
                        let notice = tr(cx, |l| match &model {
                            Some(model) => msg::native::run_group_keep_failed(
                                l,
                                model.as_str(),
                                error.as_str(),
                            ),
                            None => msg::native::run_group_keep_none_failed(l, error.as_str()),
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
        on: &RowComputer,
        resolved: RunGroupResolved,
        winner: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if let Some(first) = resolved.not_archived.first() {
            let (left, error) = (resolved.not_archived.len(), first.error.as_str());
            let notice = tr(cx, |l| {
                msg::native::run_group_not_archived_plural(l, left, error)
            });
            crate::toast::error(cx, notice);
            return;
        }
        let archived = candidates(&resolved.group, &on.source.read(cx).chats)
            .filter(|(member, _)| Some(&member.chat_id) != winner.as_ref())
            .count();
        let notice = tr(cx, |l| msg::native::run_group_archived_plural(l, archived));
        self.remember_sidebar_change(
            on,
            sidebar_undo::Change::RunGroup(resolved.group.id),
            notice,
            cx,
        );
    }

    /// Undo a choice: its chats come back and can be compared again.
    pub(super) fn reopen_run_group(
        &mut self,
        on: &RowComputer,
        group: String,
        cx: &mut Context<Self>,
    ) {
        let state = on.source.client(cx);
        let Some(engine) = state.read(cx).engine().cloned() else {
            return;
        };
        let on = on.clone();
        cx.spawn(async move |this, cx| {
            let request = ReopenRunGroup { group_id: group };
            let result = engine
                .client()
                .call_as::<RunGroup>(methods::REOPEN_RUN_GROUP, serde_json::json!(request))
                .await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(group) => {
                    let lead = group.lead.clone();
                    state.update(cx, |state, cx| {
                        state.run_groups.close_candidate();
                        state.run_groups.started(group);
                        cx.notify();
                    });
                    this.open_row(&on, RowId::Chat(lead), cx);
                }
                Err(error) => {
                    let error = error.to_string();
                    let notice = tr(cx, |l| {
                        msg::native::run_group_undo_failed(l, error.as_str())
                    });
                    crate::toast::error(cx, notice);
                }
            });
        })
        .detach();
    }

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
        let kept = winner.as_deref().and_then(|id| row.member(id));
        let (title, action) = if let Some(member) = kept {
            let model = candidate_name(member);
            (
                tr(cx, |l| {
                    msg::native::run_group_keep_this_title(l, model.as_str())
                }),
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
                                let computer = this.front_key(cx);
                                if let Some(on) = this.row_computer(&computer, cx) {
                                    this.choose_candidate(&on, group, winner, cx);
                                }
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element();
        Some(popover::modal("run-group-dialog", viewport, card))
    }
}
