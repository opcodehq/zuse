//! Compact chat/PR permission controls, backed by the owning engine's watch.
use crate::localization::message as tr;
use crate::tooltip::TooltipExt as _;
use crate::{state::AppState, theme::Theme};
use gpui::{Context, Entity, SharedString, Subscription, Task, Window, div, prelude::*, px};
use std::time::Duration;
use zuse_i18n::messages as msg;
use zuse_protocol::pr_watch::{PrWatchRequest, PrWatchStatus, SetPrWatchRequest};
use zuse_rpc::methods;

pub(crate) struct PrWatchControl {
    state: Entity<AppState>,
    request: PrWatchRequest,
    target: Option<String>,
    compact: bool,
    /// The small composer button rather than the labelled switch.
    button: bool,
    status: Option<PrWatchStatus>,
    error: Option<String>,
    connected: bool,
    busy: bool,
    _watch: Option<Task<()>>,
    action: Option<Task<()>>,
    engine: Option<crate::state::EngineHandle>,
    _state: Subscription,
}

impl PrWatchControl {
    pub(crate) fn new(
        state: Entity<AppState>,
        chat_id: String,
        url: String,
        target: Option<String>,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let observe = cx.observe(&state, |control, _, cx| {
            let engine = control.state.read(cx).engine().cloned();
            let same = match (&control.engine, &engine) {
                (Some(a), Some(b)) => a.same_connection(b),
                (None, None) => true,
                _ => false,
            };
            if !same {
                control._watch = None;
                control.action = None;
                control.connected = false;
                control.busy = false;
                control.status = None;
                control.error = None;
                control.engine = engine;
                control.connect(cx);
                cx.notify();
            }
        });
        let engine = state.read(cx).engine().cloned();
        let mut control = Self {
            state,
            request: PrWatchRequest { chat_id, url },
            target,
            compact,
            button: false,
            status: None,
            error: None,
            connected: false,
            busy: false,
            _watch: None,
            action: None,
            engine,
            _state: observe,
        };
        control.connect(cx);
        control
    }
    /// The compact auto-fix button that sits right of the composer's PR chip.
    pub(crate) fn button(
        state: Entity<AppState>,
        chat_id: String,
        url: String,
        target: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut control = Self::new(state, chat_id, url, target, true, cx);
        control.button = true;
        control
    }

    fn render_button(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = Theme::of(cx).clone();
        let status = self.status.as_ref();
        let fixing = status.is_some_and(|s| s.auto_fix);
        let repairing = status.is_some_and(|s| s.repairing);
        let exhausted = status.is_some_and(|s| s.exhausted());
        let waiting = status.is_some_and(|s| s.auto_fix && s.draft);
        let ready = self.switchable(cx);
        let gold = theme.loader_glyph().mid;
        let label = if repairing {
            "Fixing…"
        } else if waiting {
            "Waiting"
        } else if exhausted && !fixing {
            "Restart auto-fix"
        } else {
            "Auto-fix"
        };
        let tooltip = self.summary(cx).detail;
        crate::pull_request_card::retro_chip(&theme, cx)
            .id("composer-pr-auto-fix")
            .debug_selector(|| "composer-pr-auto-fix".into())
            .role(gpui::Role::Switch)
            .aria_toggled(if fixing {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .aria_label(tr(cx, msg::native::pr_watch_auto_fix))
            .tab_index(if ready { 0 } else { -1 })
            .text_color(if fixing { theme.text } else { theme.text_muted })
            .when(!ready, |el| el.opacity(0.5))
            .tooltip(crate::settings::widgets::text_tooltip(SharedString::from(
                tooltip,
            )))
            // The light: the golden pixel chase while fixing, a lit golden
            // pixel when on, an unlit one when off.
            .child(if repairing {
                crate::loaders::retro_loader(
                    format!("pr-auto-fix-working-{}", cx.entity_id()),
                    12.0,
                    theme.loader_glyph(),
                )
            } else {
                crate::pull_request_card::pixel_light(if fixing {
                    gold
                } else {
                    theme.text_muted.opacity(0.35)
                })
                .into_any_element()
            })
            .child(label)
            .when(ready, |el| {
                el.cursor_pointer()
                    .hover(|style| style.bg(theme.element_active))
                    .on_click(cx.listener(move |control, _, _, cx| {
                        cx.stop_propagation();
                        control.toggle(cx);
                    }))
            })
            .into_any_element()
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let request = self.request.clone();
        let target = self.target.clone();
        self._watch = Some(cx.spawn(async move |this, cx| {
            let mut delay = 1;
            loop {
                let params = serde_json::json!({"chatId": request.chat_id, "url": request.url, "targetDeviceId": target});
                let observed = crate::pull_request_detail::read_request(&engine, methods::OBSERVE_PR_WATCH, params, cx.background_executor().clone()).await;
                if let Err(error) = &observed {
                    let message = match error {
                        zuse_rpc::RpcError::UnknownMethod(_) => "Update Zuse on the chat's device to watch CI.".to_string(),
                        _ => error.to_string(),
                    };
                    if this.update(cx, |control, cx| { control.error = Some(message); cx.notify(); }).is_err() { return; }
                    if matches!(error, zuse_rpc::RpcError::UnknownMethod(_)) { return; }
                }
                if observed.is_ok() {
                    if let Ok(mut stream) = engine.client().subscribe_checked(methods::WATCH_PR_WATCHES, serde_json::json!({"targetDeviceId": target})).await {
                        while let Some(value) = stream.recv().await {
                            let Ok(statuses) = serde_json::from_value::<Vec<PrWatchStatus>>(value) else { break };
                            if this.update(cx, |control, cx| {
                                control.status = statuses.into_iter().find(|s| s.chat_id == request.chat_id && s.url == request.url);
                                control.error = None;
                                control.connected = true;
                                cx.notify();
                            }).is_err() { return; }
                            delay = 1;
                        }
                    }
                }
                if this.update(cx, |control, cx| { control.connected = false; cx.notify(); }).is_err() { return; }
                cx.background_executor().timer(Duration::from_secs(delay)).await;
                delay = (delay * 2).min(60);
            }
        }));
    }

    fn set(&mut self, watching: bool, auto_fix: bool, reset: bool, cx: &mut Context<Self>) {
        if self.busy || !self.connected {
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let mut params = serde_json::to_value(SetPrWatchRequest {
            watch: self.request.clone(),
            enabled: watching,
            auto_fix,
            reset_attempts: reset,
        })
        .unwrap();
        if let Some(target) = &self.target {
            params["targetDeviceId"] = target.clone().into();
        }
        self.busy = true;
        self.error = None;
        self.action = Some(cx.spawn(async move |this, cx| {
            let call = engine.client().call(methods::SET_PR_WATCH, params);
            let deadline = cx.background_executor().timer(Duration::from_secs(45));
            futures::pin_mut!(call, deadline);
            let result = match futures::future::select(call, deadline).await {
                futures::future::Either::Left((result, _)) => result,
                futures::future::Either::Right(_) => Err(zuse_rpc::RpcError::Failed("Couldn't confirm the automation setting. Reconnect to check its current state before trying again.".into())),
            };
            let _ = this.update(cx, |control, cx| {
                control.busy = false;
                match result {
                    Ok(value) => match serde_json::from_value::<PrWatchStatus>(value) {
                        Ok(status) => {
                            control.status = Some(status);
                            control.error = None;
                        }
                        Err(_) => control.error = Some(
                            "Watch update could not be confirmed. Reconnect before trying again."
                                .into(),
                        ),
                    },
                    Err(error) => control.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

/// How a line of auto-fix status reads.
#[derive(Clone, Copy, PartialEq)]
enum Tone {
    Quiet,
    Active,
    Attention,
}

/// The one line that says what auto-fix is doing and why.
struct Summary {
    tone: Tone,
    /// A few words for the row.
    text: String,
    /// The whole story, on hover.
    detail: String,
    /// The budget is spent: offer a fresh one.
    restart: bool,
}

impl PrWatchControl {
    fn writable(&self, cx: &Context<Self>) -> bool {
        self.state
            .read(cx)
            .chats
            .iter()
            .find(|c| c.id == self.request.chat_id)
            .is_some_and(|c| !c.archived && c.config.as_ref().is_some_and(|c| !c.plan))
    }

    /// Whether the switch can be turned on (or off) right now.
    fn switchable(&self, cx: &Context<Self>) -> bool {
        let Some(status) = self.status.as_ref() else {
            return false;
        };
        if !self.connected || self.busy {
            return false;
        }
        if status.auto_fix {
            return true;
        }
        // Newer hosts accept auto-fix before the first observation and on
        // drafts; older ones only once the PR was seen ready.
        let relaxed = status.pr_state.is_none()
            && self.state.read(cx).chat_host_supports(
                &self.request.chat_id,
                zuse_protocol::capabilities::PR_WATCH_DEFAULTS_V1,
            );
        self.writable(cx) && (status.can_enable_auto_fix() || relaxed)
    }

    fn summary(&self, cx: &Context<Self>) -> Summary {
        let summary = |tone, text: &str, detail: &str| Summary {
            tone,
            text: text.into(),
            detail: detail.into(),
            restart: false,
        };
        const WHAT: &str = "Fixes failing checks, review comments and merge conflicts, up to five times per PR, committing and pushing normally.";
        if let Some(error) = &self.error {
            return summary(Tone::Attention, error, error);
        }
        let Some(status) = self.status.as_ref() else {
            return summary(
                Tone::Quiet,
                if self.connected {
                    "Checking…"
                } else {
                    "Connecting…"
                },
                WHAT,
            );
        };
        match status.pr_state.as_deref() {
            Some("MERGED") => {
                return summary(Tone::Quiet, "PR merged", "Nothing left to fix.");
            }
            Some(state) if state != "OPEN" => {
                return summary(Tone::Quiet, "PR closed", "Reopen the PR to use auto-fix.");
            }
            _ => {}
        }
        let used = format!("{} of {} fixes used.", status.attempts, status.max_attempts);
        if status.repairing {
            let what = status.last_follow_up.as_deref().unwrap_or("this PR");
            return summary(Tone::Active, "Fixing…", &format!("Fixing {what}. {used}"));
        }
        if status.auto_fix {
            // Still on: this is what the next fix waits for, or why the last
            // one didn't run.
            if let Some(error) = &status.error {
                return summary(Tone::Attention, error, error);
            }
            let last = status
                .last_follow_up
                .as_ref()
                .map(|label| format!("Last fixed {label}. {used}"))
                .unwrap_or_else(|| WHAT.to_owned());
            return if status.draft {
                summary(
                    Tone::Active,
                    "Waiting for ready",
                    "Starts once the PR is marked ready for review.",
                )
            } else if status.ci == zuse_protocol::change_request_assessment::CiState::Pending {
                summary(Tone::Active, "Waiting for checks", &last)
            } else if status.attempts > 0 {
                summary(
                    Tone::Active,
                    &format!("{} of {} used", status.attempts, status.max_attempts),
                    &last,
                )
            } else {
                summary(Tone::Active, "", &last)
            };
        }
        if status.exhausted() {
            return Summary {
                restart: true,
                ..summary(
                    Tone::Attention,
                    "All fixes used",
                    &format!(
                        "Used all {} fixes. Review the changes, then restart for a fresh budget.",
                        status.max_attempts
                    ),
                )
            };
        }
        if let Some(error) = &status.error {
            return summary(Tone::Attention, error, error);
        }
        if !self.writable(cx) {
            return summary(
                Tone::Quiet,
                "Unavailable",
                "Auto-fix needs a chat that can edit files.",
            );
        }
        summary(Tone::Quiet, "", WHAT)
    }

    fn toggle(&mut self, cx: &mut Context<Self>) {
        let Some(status) = self.status.as_ref() else {
            return;
        };
        let on = !status.auto_fix;
        let reset = on && status.exhausted();
        // Off still watches the PR, so its state stays current.
        self.set(true, on, reset, cx);
    }
}

impl Render for PrWatchControl {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.button {
            return self.render_button(cx);
        }
        let theme = Theme::of(cx).clone();
        let status = self.status.as_ref();
        let fixing = status.is_some_and(|s| s.auto_fix);
        let finished = status.is_some_and(|s| s.finished());
        let switchable = self.switchable(cx);
        let summary = self.summary(cx);
        let repairing = status.is_some_and(|s| s.repairing);
        let color = match summary.tone {
            Tone::Quiet | Tone::Active => theme.text_muted,
            Tone::Attention => theme.warning,
        };
        let switch = div()
            .id("pr-auto-fix-toggle")
            .debug_selector(|| "pr-auto-fix-toggle".into())
            .role(gpui::Role::Switch)
            .aria_toggled(if fixing {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .tab_index(if switchable { 0 } else { -1 })
            .aria_label(tr(cx, msg::native::pr_watch_auto_fix))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.0))
            .rounded(px(5.0))
            .when(!switchable, |el| el.opacity(0.45))
            .focus_visible(move |el| el.border_1().border_color(theme.accent))
            .map(|el| match summary.tone {
                // What needs attention matters more here than what it does.
                Tone::Attention => el.tooltip(crate::settings::widgets::text_tooltip(
                    SharedString::from(summary.detail.clone()),
                )),
                Tone::Quiet | Tone::Active => el.tip(tr(cx, msg::native::pr_watch_auto_fix_help)),
            })
            .when(switchable, |el| {
                el.cursor_pointer()
                    .on_click(cx.listener(|control, _, _, cx| {
                        cx.stop_propagation();
                        control.toggle(cx);
                    }))
                    .on_key_down(cx.listener(move |_, event: &gpui::KeyDownEvent, _, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            // GPUI activates the focused control on key-up.
                            cx.stop_propagation();
                        }
                    }))
            })
            .when(self.compact, |el| {
                el.child(tr(cx, msg::native::pr_watch_auto_fix))
            })
            .child(crate::settings::widgets::toggle_switch(
                &theme,
                fixing,
                format!("pr-auto-fix-{}", cx.entity_id()),
            ));
        // The compact menu row only names the in-between states.
        let compact_note = match (status, self.compact) {
            (Some(s), true) if s.repairing => Some("Fixing…"),
            (Some(s), true) if s.auto_fix && s.draft => Some("Waiting for ready"),
            (Some(s), true) if !s.auto_fix && s.exhausted() => Some("Budget used"),
            _ => None,
        };
        let restart = summary.restart && switchable;
        let line = div()
            .id("pr-auto-fix-status")
            .debug_selector(|| "pr-auto-fix-status".into())
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .tooltip(crate::settings::widgets::text_tooltip(SharedString::from(
                summary.detail,
            )))
            .gap_x(px(8.0))
            .gap_y(px(2.0))
            .text_color(color)
            .when(repairing, |el| {
                el.child(crate::loaders::retro_loader(
                    format!("pr-auto-fix-working-{}", cx.entity_id()),
                    10.0,
                    theme.loader_glyph(),
                ))
            })
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(SharedString::from(summary.text)),
            )
            .when(restart, |el| {
                el.child(
                    div()
                        .id("pr-auto-fix-restart")
                        .debug_selector(|| "pr-auto-fix-restart".into())
                        .role(gpui::Role::Button)
                        .tab_index(0)
                        .cursor_pointer()
                        .text_color(theme.text)
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .hover(|style| style.underline())
                        .child("Restart")
                        .on_click(cx.listener(|control, _, _, cx| {
                            cx.stop_propagation();
                            control.set(true, true, true, cx);
                        })),
                )
            });
        let row = div()
            .id("pr-watch-controls")
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(10.0))
            .text_color(theme.text_muted);
        if self.compact {
            return row
                .text_size(crate::typography::text_xs())
                .child(switch)
                .children(compact_note.map(|note| div().child(SharedString::from(note))))
                .into_any_element();
        }
        // The status card's row: what auto-fix is doing, then its switch at
        // the edge. A finished PR has nothing to switch.
        row.text_size(crate::typography::text_xs())
            .child(line)
            .when(!finished, |el| el.child(switch))
            .into_any_element()
    }
}
