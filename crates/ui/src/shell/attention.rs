//! Snooze, Settle and Reopen. Changes are optimistic and conditional: the row
//! hides at once, and the engine accepts the change only against the policy
//! this client saw. Expiry is derived from the clock; one timer wakes the
//! shell at the nearest deadline and never writes anything.

use super::*;
use chrono::{DateTime, Local, NaiveDateTime, TimeZone};
use zuse_protocol::{AttentionChange, AttentionRequest, AttentionTarget};
use zuse_viewport::input::{Submitted, TextInput};

/// How long an unconfirmed change waits before its outcome counts as unknown.
const CHANGE_TIMEOUT: Duration = Duration::from_secs(20);

/// What the engine said about an optimistic change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    /// Stored (or an identical retry): adopt the confirming snapshot.
    Applied,
    /// The precondition no longer held; show the engine's current state.
    Conflict,
    /// Definitively refused; revert to the engine's current state.
    Rejected,
    /// Unknown (transport dropped): keep showing it until a snapshot decides.
    Lost,
}

pub(super) struct SnoozeDialog {
    /// The key of the computer whose thread it snoozes.
    computer: String,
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
    // A DST fall-back maps this local time twice; pick the earliest mapping
    // that is still in the future so a user typing it during the repeated hour
    // isn't told it's in the past.
    let until = match tz.from_local_datetime(&naive) {
        chrono::offset::LocalResult::None => {
            return Err("That time does not exist in your time zone.");
        }
        chrono::offset::LocalResult::Single(at) => at.with_timezone(&Utc),
        chrono::offset::LocalResult::Ambiguous(earliest, latest) => {
            let earliest = earliest.with_timezone(&Utc);
            if earliest > now {
                earliest
            } else {
                latest.with_timezone(&Utc)
            }
        }
    };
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

impl Shell {
    /// The stable target a sidebar row's attention controls act on.
    pub(super) fn attention_target_for_row(
        &self,
        on: &RowComputer,
        id: &str,
        cx: &App,
    ) -> Option<AttentionTarget> {
        if let Some(workspace) = RowId::parse(id).workspace() {
            return Some(AttentionTarget::CloudWorkspace {
                workspace_id: workspace.to_owned(),
            });
        }
        on.source.read(cx).attention_target(id)
    }

    /// Apply a choice now and confirm it with the engine, conditional on the
    /// stored version. The row reflects it immediately; the engine's reply (or
    /// the next snapshot) confirms it or reverts to the stored state.
    pub(super) fn change_attention(
        &mut self,
        on: &RowComputer,
        target: AttentionTarget,
        request: AttentionRequest,
        cx: &mut Context<Self>,
    ) {
        let Some(generation) = self.attention_writable(on, cx) else {
            return;
        };
        let now = Utc::now();
        let policy = request.into_policy(uuid::Uuid::new_v4().simple().to_string(), now);
        if let Err(reason) = zuse_protocol::attention::validate_policy(&policy, now) {
            self.show_notice(crate::toast::ToastKind::Error, reason, cx);
            return;
        }
        let before = on.source.read(cx).attention_policy(&target).cloned();
        self.remember_sidebar_change(
            on,
            sidebar_undo::Change::Attention {
                target: target.clone(),
                before,
                after: policy.change_id().to_owned(),
            },
            match &policy {
                zuse_protocol::AttentionPolicy::Settled { .. } => "Thread settled",
                zuse_protocol::AttentionPolicy::Snoozed { .. } => "Thread snoozed",
                _ => "Thread reopened",
            },
            cx,
        );
        let change = on.source.update(cx, |state, cx| {
            let change = state.begin_attention_change(&target, policy);
            cx.notify();
            change
        });
        self.send_attention_change(on, change, generation, cx);
    }

    pub(super) fn restore_attention_policy(
        &mut self,
        on: &RowComputer,
        target: AttentionTarget,
        previous: Option<zuse_protocol::AttentionPolicy>,
        cx: &mut Context<Self>,
    ) {
        let Some(generation) = self.attention_writable(on, cx) else {
            return;
        };
        let id = uuid::Uuid::new_v4().simple().to_string();
        let policy = match previous {
            Some(zuse_protocol::AttentionPolicy::Settled { .. }) => {
                zuse_protocol::AttentionPolicy::Settled { change_id: id }
            }
            Some(zuse_protocol::AttentionPolicy::Snoozed { until, since, .. })
                if until > Utc::now() =>
            {
                zuse_protocol::AttentionPolicy::Snoozed {
                    change_id: id,
                    until,
                    since,
                }
            }
            _ => zuse_protocol::AttentionPolicy::Active { change_id: id },
        };
        let change = on.source.update(cx, |state, cx| {
            let change = state.begin_attention_change(&target, policy);
            cx.notify();
            change
        });
        self.send_attention_change(on, change, generation, cx);
    }

    /// The runtime generation to tag a write with, or `None` (after telling
    /// the user) when this engine can't take attention writes right now.
    fn attention_writable(&mut self, on: &RowComputer, cx: &mut Context<Self>) -> Option<u64> {
        let state = on.source.read(cx);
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
        on: &RowComputer,
        change: AttentionChange,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        let Some(engine) = on.source.read(cx).engine().cloned() else {
            return;
        };
        let id = change.policy.change_id().to_owned();
        let target = change.target.clone();
        let computer = on.key.clone();
        let state = on.source.client(cx);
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
                        let state = state.read(cx);
                        if state.runtime_generation == generation
                            && state.attention_change_is_pending(&target, &id)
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
                shell.on_row_computer(&computer, cx, |shell, on, cx| {
                    shell.finish_attention_change(on, &id, generation, result, cx)
                })
            })
            .ok();
        })
        .detach();
    }

    fn finish_attention_change(
        &mut self,
        on: &RowComputer,
        change_id: &str,
        generation: u64,
        result: Result<serde_json::Value, zuse_rpc::RpcError>,
        cx: &mut Context<Self>,
    ) {
        // A reply from a previous account/organization runtime never touches
        // the current one.
        if on.source.read(cx).runtime_generation != generation {
            return;
        }
        let (outcome, reply, error) = classify_reply(result);
        on.source.update(cx, |state, cx| {
            // Lost outcomes keep the optimistic row until a snapshot decides.
            state.resolve_attention_change(change_id, outcome == Outcome::Lost, reply);
            cx.notify();
        });
        match outcome {
            Outcome::Applied => {}
            Outcome::Conflict => self.show_notice(
                crate::toast::ToastKind::Info,
                "This thread changed on another device. Showing its latest state.",
                cx,
            ),
            Outcome::Rejected => self.show_notice(
                crate::toast::ToastKind::Error,
                match error {
                    Some(error) => format!("Couldn't change this thread: {error}"),
                    None => "Couldn't change this thread.".to_owned(),
                },
                cx,
            ),
            Outcome::Lost => self.show_notice(
                crate::toast::ToastKind::Info,
                "Couldn't confirm the change yet. The sidebar shows it until the engine answers.",
                cx,
            ),
        }
    }

    /// Every live member of `section` is quiet (and at least one exists).
    pub(super) fn section_hidden_by_attention(
        &self,
        on: &RowComputer,
        section: &zuse_protocol::SidebarSection,
        cx: &App,
    ) -> bool {
        let state = on.source.read(cx);
        let now = Utc::now();
        let mut members = state
            .chats
            .iter()
            .filter(|chat| !chat.archived && section.session_ids.contains(&chat.id))
            .peekable();
        members.peek().is_some() && members.all(|chat| state.attention_quiet(&chat.id, now))
    }

    pub(super) fn reopen_attention(
        &mut self,
        on: &RowComputer,
        target: AttentionTarget,
        cx: &mut Context<Self>,
    ) {
        self.change_attention(on, target, AttentionRequest::Active, cx);
    }

    /// Menu rows for a sidebar thread, captain or cloud workspace.
    pub(super) fn render_attention_menu_rows(
        &self,
        on: &RowComputer,
        id: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        self.render_attention_choices(on, id, false, theme, cx)
    }

    pub(super) fn render_attention_choices(
        &self,
        on: &RowComputer,
        id: &str,
        snooze_only: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let state = on.source.read(cx);
        if !state.attention_supported() {
            return Vec::new();
        }
        let Some(target) = self.attention_target_for_row(on, id, cx) else {
            return Vec::new();
        };
        let now = Utc::now();
        // Reopen targets whatever actually silences this row: a worker's
        // captain when it is quiet only through it (matching the row label),
        // else the row's own policy. Cloud rows aren't chats, so fall back to
        // the own target there.
        let reopen_target = state.attention_view().quiet_source(id, now).or_else(|| {
            if let AttentionTarget::CloudWorkspace { workspace_id } = &target {
                let teammate = state
                    .cloud_sidebar_workspaces(cx)
                    .iter()
                    .find(|row| row["workspaceId"].as_str() == Some(workspace_id.as_str()))
                    .and_then(|row| row["lastTeammateMessageAt"].as_i64());
                return super::sidebar_model::CloudRow::viewer_attention(
                    state.attention_entries(),
                    workspace_id,
                    now,
                    teammate,
                )
                .quiet()
                .then(|| target.clone());
            }
            state
                .attention_policy(&target)
                .filter(|p| p.quiet(now))
                .map(|_| target.clone())
        });
        let mut items: Vec<(&'static str, &'static str, &'static str)> = Vec::new();
        if reopen_target.is_some() && !snooze_only {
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
        if !snooze_only {
            rows.push(popover::menu_separator().into_any_element());
        }
        for (action, label, glyph) in items {
            if snooze_only && action == "settle" {
                continue;
            }
            let key = SharedString::from(format!("chat-menu-{action}"));
            let target = target.clone();
            let reopen_target = reopen_target.clone();
            let computer = on.key.clone();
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
                        let Some(on) = &this.row_computer(&computer, cx) else {
                            return;
                        };
                        let target = target.clone();
                        let request = match action {
                            "reopen" => {
                                // Reopen the silencing target (the captain for a
                                // worker quiet through it), not the row's own.
                                let t = reopen_target.clone().unwrap_or_else(|| target.clone());
                                this.change_attention(on, t, AttentionRequest::Active, cx);
                                return;
                            }
                            "snooze-hour" => {
                                AttentionRequest::Snoozed(Utc::now() + chrono::Duration::hours(1))
                            }
                            "snooze-tomorrow" => {
                                AttentionRequest::Snoozed(tomorrow_morning(Local::now()))
                            }
                            "settle" => AttentionRequest::Settled,
                            "snooze-custom" => {
                                this.open_snooze_dialog(on, target, window, cx);
                                return;
                            }
                            _ => unreachable!(),
                        };
                        this.change_attention(on, target, request, cx);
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
        on: &RowComputer,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = on.source.read(cx);
        let computer = on.key.clone();
        let now = Utc::now();
        let (label, target) = match self.chat(cx).front.cloud() {
            Some(view) => {
                let workspace_id = &view.read(cx).target.workspace;
                let target = AttentionTarget::CloudWorkspace {
                    workspace_id: workspace_id.clone(),
                };
                let effective = self
                    .cloud_sidebar_row(workspace_id, cx)
                    .map(|row| row.attention(state.attention_entries(), now))
                    .or_else(|| {
                        state
                            .attention_policy(&target)
                            .map(|policy| policy.state(now))
                    })?;
                if !effective.quiet() {
                    return None;
                }
                (crate::state::attention_label(effective, now), target)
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
                            let target = target.clone();
                            this.on_row_computer(&computer, cx, |this, on, cx| {
                                this.reopen_attention(on, target, cx)
                            });
                        })),
                )
                .into_any_element(),
        )
    }

    pub(super) fn open_snooze_dialog(
        &mut self,
        on: &RowComputer,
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
        let generation = on.source.read(cx).runtime_generation;
        self.snooze_dialog = Some(SnoozeDialog {
            computer: on.key.clone(),
            generation,
            target,
            input,
            error: None,
            _submit: submit,
        });
        cx.notify();
    }

    fn submit_snooze_dialog(&mut self, cx: &mut Context<Self>) {
        let Some(on) = self
            .snooze_dialog
            .as_ref()
            .and_then(|dialog| self.row_computer(&dialog.computer, cx))
        else {
            self.snooze_dialog = None;
            cx.notify();
            return;
        };
        let on = &on;
        let Some(dialog) = &mut self.snooze_dialog else {
            return;
        };
        if dialog.generation != on.source.read(cx).runtime_generation {
            self.snooze_dialog = None;
            cx.notify();
            return;
        }
        let text = dialog.input.read(cx).value(cx);
        match parse_snooze_input(&text, &Local, Utc::now()) {
            Ok(until) => {
                let target = dialog.target.clone();
                self.snooze_dialog = None;
                self.change_attention(on, target, AttentionRequest::Snoozed(until), cx);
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
    pub(super) fn schedule_attention_wake(&mut self, on: &RowComputer, cx: &mut Context<Self>) {
        let next = zuse_protocol::attention::next_deadline(
            on.source.read(cx).attention_entries(),
            Utc::now(),
        );
        if self
            .rows_ref(&on.key)
            .and_then(|rows| rows.attention_wake.as_ref())
            .map(|(at, _)| *at)
            == next
        {
            return;
        }
        let state = on.source.client(cx).downgrade();
        let key = on.key.clone();
        self.rows_of(&on.key).attention_wake = next.map(|at| {
            // Clamped: a far deadline re-arms after the bounded wait (the
            // redraw reschedules from the persisted UTC deadline); nothing
            // is written and no `Instant` arithmetic can overflow.
            let wait =
                zuse_protocol::attention::timer_delay(at, Utc::now()) + Duration::from_millis(50);
            let task = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                this.update(cx, |shell, cx| {
                    shell.rows_of(&key).attention_wake = None;
                    state.update(cx, |_, cx| cx.notify()).ok();
                    cx.notify();
                })
                .ok();
            });
            (at, task)
        });
    }

    /// A scope switch voids the open custom-snooze dialog.
    pub(super) fn close_stale_snooze_dialog(&mut self, on: &RowComputer, cx: &mut Context<Self>) {
        let generation = on.source.read(cx).runtime_generation;
        if self
            .snooze_dialog
            .as_ref()
            .is_some_and(|dialog| dialog.computer == on.key && dialog.generation != generation)
        {
            self.snooze_dialog = None;
            cx.notify();
        }
    }
}
