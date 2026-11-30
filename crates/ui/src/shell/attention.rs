//! Snooze, Settle and Reopen. Changes are optimistic and conditional: the row
//! hides at once, the engine accepts the change only against the policy this
//! client saw, and Undo is itself a conditional change against the version it
//! wrote. Expiry is derived from the clock; one timer wakes the shell at the
//! nearest deadline and never writes anything.

use super::*;
use crate::state::AttentionChangeMeta;
use chrono::{DateTime, Local, NaiveDateTime, TimeZone};
use zuse_protocol::attention::changes::{Next, Outcome, UndoRefused};
use zuse_protocol::{AttentionChange, AttentionRequest, AttentionTarget};
use zuse_viewport::input::{Submitted, TextInput};

/// How long an unconfirmed change waits before its outcome counts as unknown.
const CHANGE_TIMEOUT: Duration = Duration::from_secs(20);

pub(super) struct SnoozeDialog {
    target: AttentionTarget,
    /// The runtime it was opened in; a scope switch closes it.
    pub(super) generation: u64,
    input: Entity<TextInput>,
    error: Option<SharedString>,
    _submit: Subscription,
}

/// Tomorrow at 9:00 in the user's time zone.
pub(crate) fn tomorrow_morning(now: DateTime<Local>) -> DateTime<Utc> {
    let day = now.date_naive().succ_opt().unwrap_or(now.date_naive());
    let nine = day.and_hms_opt(9, 0, 0).expect("valid time");
    Local
        .from_local_datetime(&nine)
        .earliest()
        // A DST gap at 9:00 is not a real case, but never fail the preset.
        .unwrap_or_else(|| now + chrono::Duration::days(1))
        .with_timezone(&Utc)
}

/// A custom deadline typed as local `YYYY-MM-DD HH:MM` (a `T` works too).
pub(crate) fn parse_snooze_input(
    text: &str,
    tz: &impl TimeZone,
    now: DateTime<Utc>,
) -> Result<DateTime<Utc>, &'static str> {
    let text = text.trim().replace('T', " ");
    let naive = NaiveDateTime::parse_from_str(&text, "%Y-%m-%d %H:%M")
        .map_err(|_| "Enter a date and time like 2026-12-01 09:00.")?;
    let until = tz
        .from_local_datetime(&naive)
        .earliest()
        .ok_or("That time does not exist in your time zone.")?
        .with_timezone(&Utc);
    if until <= now {
        return Err("Choose a time in the future.");
    }
    Ok(until)
}

/// Map an engine reply to the change's outcome. Transport failures are
/// unknown (the request may have landed); every other error is definitive.
pub(crate) fn classify_reply(
    result: Result<serde_json::Value, zuse_rpc::RpcError>,
) -> (
    Outcome,
    Option<zuse_protocol::SidebarPreferencesState>,
    Option<String>,
) {
    use zuse_rpc::RpcError;
    match result {
        Ok(value) => match sidebar_pins::preferences_reply(value) {
            Ok(prefs) => (Outcome::Applied, Some(prefs), None),
            // Accepted but unreadable: let the watch decide.
            Err(_) => (Outcome::Lost, None, None),
        },
        Err(RpcError::Capability(code)) if code.contains(crate::shell::ATTENTION_CONFLICT_CODE) => {
            (Outcome::Conflict, None, None)
        }
        Err(RpcError::Transport(_) | RpcError::Closed) => (Outcome::Lost, None, None),
        Err(error) => (Outcome::Rejected, None, Some(error.to_string())),
    }
}

fn confirmation(request: AttentionRequest, now: DateTime<Utc>) -> String {
    match request {
        AttentionRequest::Active => "Back in your sidebar".into(),
        AttentionRequest::Settled => "Settled".into(),
        AttentionRequest::Snoozed(until) => {
            crate::state::attention_label(zuse_protocol::AttentionState::Snoozed { until }, now)
        }
    }
}

impl Shell {
    /// The stable target a sidebar row's attention controls act on.
    pub(super) fn attention_target_for_row(&self, id: &str, cx: &App) -> Option<AttentionTarget> {
        if let Some(workspace) = id.strip_prefix(CLOUD_ROW_PREFIX) {
            return Some(AttentionTarget::CloudWorkspace {
                workspace_id: workspace.to_owned(),
            });
        }
        self.state.read(cx).attention_target(id)
    }

    /// Apply a choice now and confirm it with the engine, conditional on the
    /// stored version. A choice made while an earlier one for the same target
    /// is unresolved waits and is sent against the version that one leaves.
    pub(super) fn change_attention(
        &mut self,
        target: AttentionTarget,
        request: AttentionRequest,
        cx: &mut Context<Self>,
    ) {
        let Some(generation) = self.attention_writable(cx) else {
            return;
        };
        let now = Utc::now();
        let policy = request.into_policy(uuid::Uuid::new_v4().simple().to_string());
        if let Err(reason) = zuse_protocol::attention::validate_policy(&policy, now) {
            self.show_notice(crate::toast::ToastKind::Error, reason, cx);
            return;
        }
        // Undo restores what was shown, including an expired snooze (Active).
        let previous = self
            .state
            .read(cx)
            .attention_policy(&target)
            .map(|p| match p.state(now) {
                zuse_protocol::AttentionState::Active => AttentionRequest::Active,
                _ => p.request(),
            })
            .unwrap_or(AttentionRequest::Active);
        let meta = AttentionChangeMeta {
            previous,
            undo: false,
        };
        let send = self.state.update(cx, |state, cx| {
            let send = state.begin_attention_change(&target, policy, meta);
            cx.notify();
            send
        });
        if let Some(change) = send {
            self.send_attention_change(change, generation, cx);
        }
    }

    /// The runtime generation to tag a write with, or `None` (after telling
    /// the user) when this engine can't take attention writes right now.
    fn attention_writable(&mut self, cx: &mut Context<Self>) -> Option<u64> {
        let state = self.state.read(cx);
        if state.engine().is_none() {
            self.show_notice(
                crate::toast::ToastKind::Error,
                "Engine not connected. Nothing was changed.",
                cx,
            );
            return None;
        }
        if !state.attention_supported() {
            self.show_notice(
                crate::toast::ToastKind::Info,
                "This computer's Zuse can't snooze or settle threads yet. Update it to use them.",
                cx,
            );
            return None;
        }
        if !state.attention_ready() {
            self.show_notice(
                crate::toast::ToastKind::Info,
                "Still loading your sidebar. Try again in a moment.",
                cx,
            );
            return None;
        }
        Some(state.runtime_generation)
    }

    /// Send one change and keep waiting for its reply: a slow reply only
    /// says so, it never abandons the request (which may still land).
    fn send_attention_change(
        &mut self,
        change: AttentionChange,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let id = change.policy.change_id().to_owned();
        let target = change.target.clone();
        cx.spawn(async move |this, cx| {
            let call = Box::pin(engine.client().call(
                methods::MUTATE,
                serde_json::json!({"op": "changeAttention", "change": change}),
            ));
            let slow = Box::pin(cx.background_executor().timer(CHANGE_TIMEOUT));
            let result = match futures::future::select(call, slow).await {
                futures::future::Either::Left((result, _)) => result,
                futures::future::Either::Right((_, call)) => {
                    this.update(cx, |shell, cx| {
                        let state = shell.state.read(cx);
                        if state.runtime_generation == generation
                            && state.attention_change_pending(&target)
                        {
                            shell.show_notice(
                                crate::toast::ToastKind::Info,
                                "Still confirming this change. The sidebar shows it until the engine answers.",
                                cx,
                            );
                        }
                    })
                    .ok();
                    call.await
                }
            };
            this.update(cx, |shell, cx| {
                shell.finish_attention_change(&id, generation, result, cx)
            })
            .ok();
        })
        .detach();
    }

    fn finish_attention_change(
        &mut self,
        change_id: &str,
        generation: u64,
        result: Result<serde_json::Value, zuse_rpc::RpcError>,
        cx: &mut Context<Self>,
    ) {
        // A reply from a previous account/organization runtime never touches
        // the current one.
        if self.state.read(cx).runtime_generation != generation {
            return;
        }
        let (outcome, reply, error) = classify_reply(result);
        let next = self.state.update(cx, |state, cx| {
            let next = state.resolve_attention_change(change_id, outcome, reply);
            cx.notify();
            next
        });
        if outcome == Outcome::Lost {
            // Kept, shown and never discarded on absence; the next snapshot
            // confirms it or sends it again.
            self.show_notice(
                crate::toast::ToastKind::Info,
                "Couldn't confirm the change yet. The sidebar shows it until the engine answers.",
                cx,
            );
        }
        self.handle_attention_decision(next, error, generation, cx);
    }

    /// Act on a decided change: confirm with Undo, explain a rollback, and
    /// send the queued choice it unblocked.
    fn handle_attention_decision(
        &mut self,
        next: Next<AttentionChangeMeta>,
        error: Option<String>,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        let (change, meta, outcome, dropped, send) = match next {
            Next::Idle => return,
            // A lost change the snapshot couldn't decide: conditional and
            // idempotent, so sending it again can't overwrite newer intent.
            Next::Resend(change) => return self.send_attention_change(change, generation, cx),
            Next::Resolved {
                change,
                meta,
                outcome,
                dropped,
                send,
            } => (change, meta, outcome, dropped, send),
        };
        let superseded = send.is_some();
        if let Some((queued, _)) = send {
            self.send_attention_change(queued, generation, cx);
        }
        let notice = |shell: &mut Self, kind, text: &str, cx: &mut Context<Self>| {
            shell.show_notice(kind, text.to_owned(), cx)
        };
        match outcome {
            Outcome::Applied if meta.undo || superseded => {}
            Outcome::Applied => self.offer_attention_undo(&change, meta.previous, generation, cx),
            Outcome::Conflict => notice(
                self,
                crate::toast::ToastKind::Info,
                if meta.undo {
                    "This thread changed on another device, so Undo was skipped."
                } else if dropped {
                    "This thread changed on another device, so your latest choices weren't applied."
                } else {
                    "This thread changed on another device. Showing its latest state."
                },
                cx,
            ),
            Outcome::Rejected | Outcome::Lost => match error {
                Some(error) => self.show_notice(
                    crate::toast::ToastKind::Error,
                    format!("Couldn't change this thread: {error}"),
                    cx,
                ),
                None => notice(
                    self,
                    crate::toast::ToastKind::Info,
                    "The connection dropped before the change was saved. Showing the thread's current state.",
                    cx,
                ),
            },
        }
    }

    /// Undo is a conditional change against the version just written, bound
    /// to the runtime it was offered in.
    fn offer_attention_undo(
        &mut self,
        change: &AttentionChange,
        previous: AttentionRequest,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        let request = change.policy.request();
        let target = change.target.clone();
        let written = change.policy.change_id().to_owned();
        let shell = cx.entity().downgrade();
        crate::toast::with_action(
            cx,
            crate::toast::ToastKind::Info,
            confirmation(request, Utc::now()),
            format!("attention-undo:{}", target.registry_id()),
            "Undo",
            move |_, cx| {
                shell
                    .update(cx, |shell, cx| {
                        shell.undo_attention(target.clone(), previous, &written, generation, cx)
                    })
                    .ok();
            },
        );
    }

    pub(super) fn undo_attention(
        &mut self,
        target: AttentionTarget,
        previous: AttentionRequest,
        written: &str,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        // Checked before anything is sent: an Undo offered for another
        // account/organization is void.
        if self.state.read(cx).runtime_generation != generation {
            return;
        }
        let policy = previous.into_policy(uuid::Uuid::new_v4().simple().to_string());
        if zuse_protocol::attention::validate_policy(&policy, Utc::now()).is_err() {
            // The snooze Undo would restore has expired meanwhile.
            let policy = AttentionRequest::Active.into_policy(policy.change_id().to_owned());
            return self.send_undo(target, policy, written, generation, cx);
        }
        self.send_undo(target, policy, written, generation, cx);
    }

    fn send_undo(
        &mut self,
        target: AttentionTarget,
        policy: zuse_protocol::AttentionPolicy,
        written: &str,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        let result = self.state.update(cx, |state, cx| {
            let result = state.begin_attention_undo(&target, policy, written);
            cx.notify();
            result
        });
        match result {
            Ok(change) => self.send_attention_change(change, generation, cx),
            Err(UndoRefused::Pending) => self.show_notice(
                crate::toast::ToastKind::Info,
                "A newer change to this thread is still being saved, so Undo was skipped.",
                cx,
            ),
            Err(UndoRefused::Superseded) => self.show_notice(
                crate::toast::ToastKind::Info,
                "This thread changed since, so Undo was skipped.",
                cx,
            ),
        }
    }

    /// Decisions snapshots made on their own (a lost reply proved applied or
    /// not), drained whenever app state changes.
    pub(super) fn drain_attention_decisions(&mut self, cx: &mut Context<Self>) {
        let decisions = self
            .state
            .update(cx, |state, _| state.take_attention_decisions());
        let generation = self.state.read(cx).runtime_generation;
        for next in decisions {
            self.handle_attention_decision(next, None, generation, cx);
        }
    }

    /// Every live member of `section` is quiet (and at least one exists).
    pub(super) fn section_hidden_by_attention(
        &self,
        section: &zuse_protocol::SidebarSection,
        cx: &App,
    ) -> bool {
        let state = self.state.read(cx);
        let now = Utc::now();
        let mut members = state
            .chats
            .iter()
            .filter(|chat| !chat.archived && section.session_ids.contains(&chat.id))
            .peekable();
        members.peek().is_some() && members.all(|chat| state.attention_quiet(&chat.id, now))
    }

    pub(super) fn reopen_attention(&mut self, target: AttentionTarget, cx: &mut Context<Self>) {
        self.change_attention(target, AttentionRequest::Active, cx);
    }

    /// Menu rows for a sidebar thread, captain or cloud workspace.
    pub(super) fn render_attention_menu_rows(
        &self,
        id: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let state = self.state.read(cx);
        if !state.attention_supported() {
            return Vec::new();
        }
        let Some(target) = self.attention_target_for_row(id, cx) else {
            return Vec::new();
        };
        let now = Utc::now();
        let quiet = state
            .attention_policy(&target)
            .is_some_and(|p| p.quiet(now));
        let mut items: Vec<(&'static str, &'static str, &'static str)> = Vec::new();
        if quiet {
            items.push(("reopen", "Reopen", icons::ARROW_UP_RIGHT));
        }
        items.extend([
            ("snooze-hour", "Snooze 1 hour", icons::CLOCK_CIRCLE),
            (
                "snooze-tomorrow",
                "Snooze until tomorrow",
                icons::CLOCK_CIRCLE,
            ),
            ("snooze-custom", "Snooze until…", icons::CLOCK_CIRCLE),
            ("settle", "Settle", icons::CHECK_CIRCLE),
        ]);
        let mut rows = Vec::with_capacity(items.len() + 1);
        rows.push(popover::menu_separator().into_any_element());
        for (action, label, glyph) in items {
            let key = SharedString::from(format!("chat-menu-{action}"));
            let target = target.clone();
            rows.push(
                popover::menu_row(theme, false, key.clone())
                    .id(key.clone())
                    .debug_selector(move || key.to_string())
                    .role(gpui::Role::MenuItem)
                    .py(px(4.))
                    .gap(px(8.))
                    .text_size(crate::typography::text_xs())
                    .child(icon(glyph).size(px(14.)).text_color(theme.text_muted))
                    .child(label)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_chat_menu(cx);
                        this.close_zapper_menu(cx);
                        let target = target.clone();
                        let request = match action {
                            "reopen" => AttentionRequest::Active,
                            "snooze-hour" => {
                                AttentionRequest::Snoozed(Utc::now() + chrono::Duration::hours(1))
                            }
                            "snooze-tomorrow" => {
                                AttentionRequest::Snoozed(tomorrow_morning(Local::now()))
                            }
                            "settle" => AttentionRequest::Settled,
                            "snooze-custom" => {
                                this.open_snooze_dialog(target, window, cx);
                                return;
                            }
                            _ => unreachable!(),
                        };
                        this.change_attention(target, request, cx);
                    }))
                    .into_any_element(),
            );
        }
        rows
    }

    /// "Settled · Reopen" for the open conversation, when it is quiet.
    /// Viewing a quiet thread never reopens it by itself.
    pub(super) fn render_attention_pill(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = self.state.read(cx);
        let now = Utc::now();
        let (label, target) = match &self.cloud_conversation {
            Some(view) => {
                let target = AttentionTarget::CloudWorkspace {
                    workspace_id: view.read(cx).target.workspace.clone(),
                };
                let policy = state.attention_policy(&target).filter(|p| p.quiet(now))?;
                (
                    crate::state::attention_label(policy.state(now), now),
                    target,
                )
            }
            None => {
                let chat = state.selected_chat.clone()?;
                (
                    state.attention_label(&chat, now)?,
                    state.attention_view().quiet_source(&chat, now)?,
                )
            }
        };
        Some(
            div()
                .id("attention-quiet-pill")
                .debug_selector(|| "attention-quiet-pill".into())
                .flex_none()
                .mr(px(6.))
                .px(px(8.))
                .h(px(22.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded_full()
                .bg(theme.ink(0.05))
                .text_size(crate::typography::text_xs())
                .text_color(theme.text_muted)
                .child(
                    icon(icons::CLOCK_CIRCLE)
                        .size(px(12.))
                        .text_color(theme.text_muted),
                )
                .child(label)
                .child(
                    div()
                        .id("attention-reopen")
                        .debug_selector(|| "attention-reopen".into())
                        .role(gpui::Role::Button)
                        .cursor_pointer()
                        .text_color(theme.text)
                        .hover(|d| d.text_color(theme.text_strong))
                        .child("Reopen")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.reopen_attention(target.clone(), cx);
                        })),
                )
                .into_any_element(),
        )
    }

    pub(super) fn open_snooze_dialog(
        &mut self,
        target: AttentionTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let suggestion = tomorrow_morning(Local::now())
            .with_timezone(&Local)
            .format("%Y-%m-%d %H:%M")
            .to_string();
        let input = cx.new(|cx| {
            let mut input = TextInput::new("YYYY-MM-DD HH:MM", window, cx);
            input.set_value(suggestion, cx);
            input
        });
        window.focus(&input.focus_handle(cx), cx);
        let submit = cx.subscribe(&input, |this, _, _: &Submitted, cx| {
            this.submit_snooze_dialog(cx)
        });
        let generation = self.state.read(cx).runtime_generation;
        self.snooze_dialog = Some(SnoozeDialog {
            generation,
            target,
            input,
            error: None,
            _submit: submit,
        });
        cx.notify();
    }

    fn submit_snooze_dialog(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.snooze_dialog else {
            return;
        };
        if dialog.generation != self.state.read(cx).runtime_generation {
            self.snooze_dialog = None;
            cx.notify();
            return;
        }
        let text = dialog.input.read(cx).value(cx);
        match parse_snooze_input(&text, &Local, Utc::now()) {
            Ok(until) => {
                let target = dialog.target.clone();
                self.snooze_dialog = None;
                self.change_attention(target, AttentionRequest::Snoozed(until), cx);
            }
            Err(reason) => dialog.error = Some(reason.into()),
        }
        cx.notify();
    }

    pub(super) fn render_snooze_dialog(
        &self,
        viewport: gpui::Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let dialog = self.snooze_dialog.as_ref()?;
        let theme = Theme::of(cx).for_popup();
        let card = popover::dialog_card(&theme)
            .id("snooze-thread")
            .child(popover::dialog_title(&theme, "Snooze until"))
            .child(popover::dialog_field(
                dialog.input.clone().into_any_element(),
            ))
            .when_some(dialog.error.clone(), |card, error| {
                card.child(
                    div()
                        .px(px(16.))
                        .text_size(crate::typography::text_xs())
                        .text_color(theme.danger)
                        .child(error),
                )
            })
            .child(
                popover::dialog_footer(&theme)
                    .child(
                        popover::btn_ghost(&theme, "Cancel", "snooze-cancel")
                            .id("snooze-cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.snooze_dialog = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        popover::btn_primary(&theme, "Snooze")
                            .id("snooze-confirm")
                            .on_click(cx.listener(|this, _, _, cx| this.submit_snooze_dialog(cx))),
                    ),
            )
            .into_any_element();
        Some(popover::modal("snooze-thread-dialog", viewport, card))
    }

    /// Keep one wake-up for the nearest snooze deadline. It only redraws:
    /// the returning thread reappears quietly, with its current status, and
    /// alert baselines already moved past anything that happened meanwhile.
    pub(super) fn schedule_attention_wake(&mut self, cx: &mut Context<Self>) {
        let next = zuse_protocol::attention::next_deadline(
            self.state.read(cx).attention_entries(),
            Utc::now(),
        );
        if self.attention_wake.as_ref().map(|(at, _)| *at) == next {
            return;
        }
        self.attention_wake = next.map(|at| {
            // Clamped: a far deadline re-arms after the bounded wait (the
            // redraw reschedules from the persisted UTC deadline); nothing
            // is written and no `Instant` arithmetic can overflow.
            let wait =
                zuse_protocol::attention::timer_delay(at, Utc::now()) + Duration::from_millis(50);
            let task = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                this.update(cx, |shell, cx| {
                    shell.attention_wake = None;
                    shell.state.update(cx, |_, cx| cx.notify());
                    cx.notify();
                })
                .ok();
            });
            (at, task)
        });
    }

    pub(super) fn set_worker_sidebar_mode(
        &mut self,
        mode: zuse_protocol::WorkerSidebarMode,
        cx: &mut Context<Self>,
    ) {
        let Some(generation) = self.attention_writable(cx) else {
            return;
        };
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(
                    methods::MUTATE,
                    serde_json::json!({"op": "setWorkerSidebarMode", "mode": mode}),
                )
                .await
                .map_err(|error| error.to_string())
                .and_then(sidebar_pins::preferences_reply);
            this.update(cx, |shell, cx| {
                // Never applied to (or reported in) another account's scope.
                if shell.state.read(cx).runtime_generation != generation {
                    return;
                }
                match result {
                    Ok(value) => shell.state.update(cx, |state, cx| {
                        if state.apply_sidebar_preferences(value) {
                            cx.notify();
                        }
                    }),
                    Err(error) => shell.show_notice(
                        crate::toast::ToastKind::Error,
                        format!("Couldn't change how threads show: {error}"),
                        cx,
                    ),
                }
            })
            .ok();
        })
        .detach();
    }

    /// A scope switch voids the open custom-snooze dialog.
    pub(super) fn close_stale_snooze_dialog(&mut self, cx: &mut Context<Self>) {
        let generation = self.state.read(cx).runtime_generation;
        if self
            .snooze_dialog
            .as_ref()
            .is_some_and(|dialog| dialog.generation != generation)
        {
            self.snooze_dialog = None;
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_deadlines_are_local_future_and_well_formed() {
        let tz = chrono::FixedOffset::east_opt(-5 * 3600).unwrap();
        let now = Utc.with_ymd_and_hms(2026, 11, 30, 12, 0, 0).unwrap();
        assert_eq!(
            parse_snooze_input("2026-12-01 09:00", &tz, now),
            Ok(Utc.with_ymd_and_hms(2026, 12, 1, 14, 0, 0).unwrap())
        );
        assert_eq!(
            parse_snooze_input(" 2026-12-01T09:30 ", &tz, now),
            Ok(Utc.with_ymd_and_hms(2026, 12, 1, 14, 30, 0).unwrap())
        );
        assert!(
            parse_snooze_input("2026-11-30 06:59", &tz, now).is_err(),
            "past"
        );
        // No arbitrary maximum: years ahead is a valid snooze.
        assert_eq!(
            parse_snooze_input("2031-01-01 09:00", &tz, now),
            Ok(Utc.with_ymd_and_hms(2031, 1, 1, 14, 0, 0).unwrap())
        );
        for invalid in [
            "tomorrow",
            "2026-13-01 09:00",
            "2026-12-32 09:00",
            "2026-12-01 25:00",
            "",
        ] {
            assert!(parse_snooze_input(invalid, &tz, now).is_err(), "{invalid}");
        }
    }

    #[test]
    fn tomorrow_morning_is_nine_local_the_next_day() {
        let now = Local.with_ymd_and_hms(2026, 11, 30, 23, 30, 0).unwrap();
        let morning = tomorrow_morning(now).with_timezone(&Local);
        assert_eq!(morning.date_naive(), now.date_naive().succ_opt().unwrap());
        assert_eq!(morning.format("%H:%M").to_string(), "09:00");
    }
}
