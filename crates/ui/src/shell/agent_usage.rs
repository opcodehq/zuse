use super::*;
use gpui::{FontWeight, Hsla};
use serde_json::{Value, json};
use zuse_protocol::usage::{CostStatus, Group, ScopedSummary};

#[derive(Default)]
pub(super) struct AgentUsage {
    popup: popover::Popup<&'static str>,
    reports:
        std::collections::BTreeMap<&'static str, (Value, Option<std::sync::Arc<ScopedSummary>>)>,
    loading: std::collections::BTreeSet<&'static str>,
    by_model: bool,
    /// The machine report that backs a cloud chat's "By chat" list.
    machine: Option<(Value, Value, crate::state::EngineHandle)>,
}

/// The usage chart's blue, so meters, chart and figures read as one family.
const TONE: u32 = 0x358ff3;

fn amount(cost: Option<f64>) -> String {
    match cost {
        Some(value) if value > 0. && value < 0.01 => "<$0.01".into(),
        Some(value) => format!("${value:.2}"),
        None => "—".into(),
    }
}

fn compact(value: u64) -> String {
    match value {
        0..1_000 => value.to_string(),
        1_000..1_000_000 => format!("{:.1}K", value as f64 / 1e3),
        1_000_000..1_000_000_000 => format!("{:.1}M", value as f64 / 1e6),
        _ => format!("{:.1}B", value as f64 / 1e9),
    }
    .replace(".0", "")
}

/// Whether two reports' params ask about the same chat (or Intern). The
/// rest of the params only says when to ask again.
fn same_subject(a: &Value, b: &Value) -> bool {
    [
        "machineId",
        "threadId",
        "internId",
        "targetDeviceId",
        "expectedAccountId",
        "expectedOrganizationId",
        "viewer",
        "organization",
    ]
    .iter()
    .all(|key| a[key] == b[key])
}

struct Line {
    label: String,
    cost: Option<f64>,
    current: bool,
}

impl Line {
    fn from(group: &Group, current: Option<&str>) -> Self {
        let current = current == Some(group.key.as_str());
        Self {
            label: if current {
                "This chat".into()
            } else {
                group.label.clone()
            },
            cost: group.summary.cost_usd,
            current,
        }
    }
}

impl Shell {
    fn close_agent_usage(&mut self, cx: &mut Context<Self>) {
        if self.agent_usage.popup.begin_close() {
            popover::reap_popup(cx, |shell: &mut Self| &mut shell.agent_usage.popup);
        }
        cx.notify();
    }

    pub(super) fn render_agent_usage(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if let Some(cloud) = self.chat(cx).front.cloud() {
            let view = cloud.read(cx);
            let target = view.target.clone();
            let activity: Vec<_> = self
                .chat(cx)
                .cloud_tabs
                .conversations()
                .iter()
                .map(|tab| tab.read(cx))
                .filter(|tab| tab.target.workspace == target.workspace)
                .map(|tab| {
                    (
                        tab.target.initial_session.clone(),
                        tab.state
                            .read(cx)
                            .session_for(&tab.target.initial_session)
                            .and_then(|session| session.last_completed_turn.clone()),
                    )
                })
                .collect();
            let mut chat = json!({
                "machineId": target.workspace, "expectedAccountId": target.subject,
                "expectedOrganizationId": target.organization,
                "activity": activity,
            });
            if let Some(thread) = view.thread_id() {
                chat["threadId"] = json!(thread);
            }
            self.agent_usage.machine = None;
            return vec![self.agent_usage_button(
                "chat",
                methods::CLOUD_AGENT_USAGE,
                chat,
                target.controller.engine(),
                theme,
                cx,
            )];
        }
        self.agent_usage.machine = None;
        // The conversation in front is counted on its own computer's engine,
        // this one's or another's (an Intern's cloud computer included).
        let account = self.state.read(cx).cloud_account();
        let viewer_id = self.state.read(cx).cloud_user_id().map(str::to_owned);
        let state = self.conversation_state(cx).read(cx);
        let Some(engine) = state.engine().cloned() else {
            return Vec::new();
        };
        let local = state.selected_chat_row().map(|chat| {
            let members = zuse_protocol::view::thread_usage_members(
                &state.chats,
                chat.thread_id(),
                &chat.device_id,
            );
            let activity: Vec<_> = state
                .chats
                .iter()
                .filter(|row| members.contains(row.id.as_str()))
                .map(|row| {
                    (
                        &row.id,
                        state
                            .session_for(&row.id)
                            .and_then(|session| session.last_completed_turn.as_deref()),
                    )
                })
                .collect();
            json!({
                "threadId":chat.thread_id(),"targetDeviceId":chat.device_id,
                "viewer":viewer_id,
                "organization":account.as_ref().and_then(|account| account["orgId"].as_str()),
                "activity":activity,
            })
        });
        let viewer = account
            .as_ref()
            .map(|account| json!([account["user"]["id"], account["orgId"]]));
        let intern = self.selected_intern(cx);
        let mut buttons = Vec::new();
        if let Some(intern) = intern {
            buttons.push(self.agent_usage_button(
                "intern",
                zuse_protocol::usage::INTERN_SUMMARY,
                json!({
                    "internId":intern.id,"targetDeviceId":intern.config.home_device_id,
                    "revision":intern.revision,
                    "activityRevision":intern.activity_revision,
                    "viewer":viewer,
                }),
                engine,
                theme,
                cx,
            ));
        } else if let Some(params) = local {
            buttons.push(self.agent_usage_button(
                "chat",
                zuse_protocol::usage::SUMMARY,
                params,
                engine,
                theme,
                cx,
            ));
        }
        buttons
    }

    /// The cost of `scope`'s last report, for tests.
    #[cfg(test)]
    pub(super) fn agent_usage_cost(&self, scope: &str) -> Option<f64> {
        self.agent_usage
            .reports
            .get(scope)?
            .1
            .as_ref()?
            .summary
            .cost_usd
    }

    fn agent_usage_report(
        &self,
        scope: &'static str,
        params: &Value,
    ) -> Option<std::sync::Arc<ScopedSummary>> {
        self.agent_usage
            .reports
            .get(scope)
            .filter(|(key, _)| key == params)
            .and_then(|(_, report)| report.clone())
    }

    fn agent_usage_button(
        &mut self,
        scope: &'static str,
        method: &'static str,
        params: Value,
        engine: crate::state::EngineHandle,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self
            .agent_usage
            .reports
            .get(scope)
            .is_none_or(|(key, _)| *key != params)
        {
            self.request_agent_usage(scope, method, params.clone(), engine.clone(), cx);
        }
        let report = self.agent_usage_report(scope, &params);
        let open = self.agent_usage.popup.get() == Some(&scope);
        let label = if scope == "intern" {
            "Intern usage"
        } else {
            "Chat usage"
        };
        let display = report
            .as_ref()
            .map(|report| amount(Some(report.summary.cost_usd.unwrap_or(0.))));
        // The Intern's button sits over the top of its panel.
        let top = if scope == "intern" {
            self.intern_top_theme(theme, cx)
        } else {
            theme.clone()
        };
        let mut button = div()
            .id(SharedString::from(format!("agent-usage-{scope}")))
            .role(gpui::Role::Button)
            .aria_label(label)
            .aria_expanded(open)
            .flex_none()
            .h(px(24.))
            .px(px(8.))
            .flex()
            .items_center()
            .rounded(px(6.))
            .text_size(px(12.))
            .font_features(crate::typography::tabular())
            .text_color(if display.is_some() {
                top.text
            } else {
                top.text_muted
            })
            .when(open, |div| div.bg(top.element_hover))
            .hover(|div| div.bg(top.element_hover))
            .cursor_pointer()
            .child(SensitiveText::new(display.unwrap_or_else(|| "$—".into())))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, _| {
                    window.prevent_default();
                    this.agent_usage.popup.note_trigger_press();
                }),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.agent_usage.popup.take_press_was_open()
                    && this.agent_usage.popup.get() == Some(&scope)
                {
                    this.close_agent_usage(cx);
                    return;
                }
                this.agent_usage.popup.open(scope);
                this.agent_usage.by_model = false;
                if !this.agent_usage.loading.contains(scope) {
                    this.request_agent_usage(scope, method, params.clone(), engine.clone(), cx);
                }
                if scope == "chat"
                    && let Some((machine, _, engine)) = this.agent_usage.machine.clone()
                    && !this.agent_usage.loading.contains("machine")
                {
                    this.request_agent_usage(
                        "machine",
                        methods::CLOUD_AGENT_USAGE,
                        machine,
                        engine,
                        cx,
                    );
                }
                cx.notify();
            }));
        if open {
            let loading = report.is_none() && self.agent_usage.loading.contains(scope);
            let content = self.agent_usage_card(scope, report.as_deref(), loading, theme, cx);
            button = button.relative().child(popover::anchored_menu_below_end(
                format!("agent-usage-popup-{scope}"),
                content,
                self.agent_usage.popup.closing_since(),
            ));
        }
        button.into_any_element()
    }

    fn request_agent_usage(
        &mut self,
        scope: &'static str,
        method: &'static str,
        params: Value,
        engine: crate::state::EngineHandle,
        cx: &mut Context<Self>,
    ) {
        self.agent_usage.loading.insert(scope);
        // What it cost so far stays until a newer amount is there.
        let previous = self
            .agent_usage
            .reports
            .get(scope)
            .filter(|(key, _)| same_subject(key, &params))
            .and_then(|(_, report)| report.clone());
        self.agent_usage
            .reports
            .insert(scope, (params.clone(), previous));
        cx.spawn(async move |this, cx| {
            let call_params = params.clone();
            let result = Tokio::spawn(cx, async move {
                engine.client().call_scoped(method, call_params).await
            })
            .await;
            let report = result.ok().and_then(Result::ok).and_then(|mut value| {
                if method == methods::CLOUD_AGENT_USAGE {
                    value = value.get_mut("data")?.take();
                }
                serde_json::from_value::<ScopedSummary>(value)
                    .ok()
                    .map(std::sync::Arc::new)
            });
            let _ = this.update(cx, |this, cx| {
                let Some((key, entry)) = this.agent_usage.reports.get_mut(scope) else {
                    return;
                };
                if key == &params {
                    if report.is_some() {
                        *entry = report;
                    }
                    this.agent_usage.loading.remove(scope);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn intern_worker_usage(
        &self,
        intern: &zuse_protocol::interns::Intern,
        chat: &str,
        cx: &App,
    ) -> Option<String> {
        let state = self.state.read(cx);
        let viewer = state
            .cloud_account()
            .map(|account| json!([account["user"]["id"], account["orgId"]]));
        let (scope, report) = self.agent_usage.reports.get("intern")?;
        if scope["internId"] != intern.id
            || scope["revision"] != intern.revision
            || scope["viewer"] != json!(viewer)
        {
            return None;
        }
        report
            .as_ref()?
            .by_chat
            .iter()
            .find(|row| row.key == chat)
            .map(|row| amount(row.summary.cost_usd))
    }

    fn agent_usage_card(
        &self,
        scope: &'static str,
        report: Option<&ScopedSummary>,
        loading: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let popup = theme.for_popup();
        // Frame + inset card: the usage dashboard's surface language at popover scale.
        let frame = popover::popover_card_flush(&popup)
            .id("agent-usage-card")
            .w(px(320.))
            .p(px(4.))
            .flex()
            .flex_col()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_agent_usage(cx)))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.close_agent_usage(cx);
                    cx.stop_propagation();
                }
            }));
        let muted = |text: String| {
            div()
                .text_size(px(11.))
                .text_color(theme.text_muted)
                .child(SensitiveText::new(text))
        };
        let inner = || {
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .px(px(14.))
                .pt(px(14.))
                .pb(px(8.))
                .rounded(px(9.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface_card)
        };
        let machine = self
            .agent_usage
            .machine
            .as_ref()
            .filter(|_| scope == "chat")
            .map(|(machine, chat, _)| {
                (
                    self.agent_usage_report("machine", machine),
                    chat["chatId"].as_str().map(str::to_owned),
                )
            });
        let switchable = scope == "intern" || machine.is_some();
        let by_model = switchable && self.agent_usage.by_model;

        // Head: an eyebrow and, where there is a choice, a quiet word switch.
        let mut head = div()
            .h(px(30.))
            .pl(px(10.))
            .pr(px(6.))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .child(div().size(px(6.)).rounded(px(2.)).bg(gpui::rgb(TONE)))
                    .child(div().text_size(px(10.)).text_color(theme.text_muted).child(
                        if scope == "intern" {
                            "INTERN COST"
                        } else {
                            "CHAT COST"
                        },
                    )),
            );
        if switchable {
            let word = |id: &'static str, text: &'static str, selected: bool, model: bool| {
                div()
                    .id(id)
                    .role(gpui::Role::RadioButton)
                    .aria_selected(selected)
                    .h(px(22.))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .text_size(px(11.))
                    .cursor_pointer()
                    .text_color(if selected {
                        theme.text_strong
                    } else {
                        theme.text_muted
                    })
                    .hover(|div| div.text_color(theme.text))
                    .child(text)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.agent_usage.by_model = model;
                        cx.notify();
                    }))
            };
            head = head.child(
                div()
                    .flex()
                    .items_center()
                    .child(word("agent-usage-view-chats", "Chats", !by_model, false))
                    .child(div().w(px(1.)).h(px(9.)).bg(theme.border))
                    .child(word(
                        "agent-usage-view-models",
                        if scope == "intern" {
                            "Models · machines"
                        } else {
                            "Models"
                        },
                        by_model,
                        true,
                    )),
            );
        }
        let frame = frame.child(head);
        let Some(report) = report else {
            return frame
                .child(
                    inner().pb(px(14.)).child(muted(
                        if loading {
                            "Loading usage…"
                        } else {
                            "Usage unavailable"
                        }
                        .into(),
                    )),
                )
                .into_any_element();
        };

        // Total, with the machine it sits in or its token count.
        let context = machine
            .as_ref()
            .map(|(machine, _)| machine.as_ref().map(|m| m.summary.cost_usd.unwrap_or(0.)));
        let subline = match context {
            Some(Some(total)) => format!("of {} on this machine", amount(Some(total))),
            Some(None) => "of this machine".into(),
            None => format!("{} tokens", compact(report.summary.tokens.total())),
        };
        let cost = report.summary.cost_usd.unwrap_or(0.);
        let mut body = inner().child(
            div()
                .flex()
                .items_baseline()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(24.))
                        .line_height(px(28.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .font_features(crate::typography::tabular())
                        .text_color(theme.text_strong)
                        .child(SensitiveText::new(amount(Some(cost)))),
                )
                .child(muted(subline).min_w_0().truncate()),
        );
        let partial = report.partial || report.summary.cost_status == CostStatus::Partial;
        if partial || !report.by_funding.is_empty() {
            body = body.child(
                muted(if partial {
                    "Partial estimate".into()
                } else {
                    report
                        .by_funding
                        .iter()
                        .map(|funding| {
                            format!("{} {}", funding.label, amount(funding.summary.cost_usd))
                        })
                        .collect::<Vec<_>>()
                        .join(" · ")
                })
                .mt(px(-6.)),
            );
        }
        let lines: Vec<Line> = if by_model {
            report
                .by_model
                .iter()
                .chain(if scope == "intern" {
                    &report.by_machine[..]
                } else {
                    &[]
                })
                .map(|group| Line::from(group, None))
                .collect()
        } else if let Some((machine, current)) = &machine {
            let mut lines: Vec<Line> = machine
                .as_ref()
                .map(|machine| {
                    machine
                        .by_chat
                        .iter()
                        .map(|group| Line::from(group, current.as_deref()))
                        .collect()
                })
                .unwrap_or_default();
            lines.sort_by_key(|line| !line.current);
            lines
        } else if scope == "intern" {
            report
                .by_chat
                .iter()
                .map(|group| Line::from(group, None))
                .collect()
        } else {
            report
                .by_model
                .iter()
                .map(|group| Line::from(group, None))
                .collect()
        };
        let top = lines
            .iter()
            .map(|line| line.cost.unwrap_or(0.))
            .fold(0., f64::max)
            .max(1e-6);
        let sum: f64 = lines.iter().map(|line| line.cost.unwrap_or(0.)).sum();
        body = body.child(
            div()
                .relative()
                .w_full()
                .h(px(8.))
                .child(zuse_viewport::dither::stack(
                    lines
                        .iter()
                        .enumerate()
                        .map(|(index, line)| {
                            let share = if sum > 0. {
                                line.cost.unwrap_or(0.) / sum
                            } else {
                                0.
                            };
                            (share as f32, series(index, &popup))
                        })
                        .collect(),
                    popup.text_muted.opacity(0.3),
                )),
        );
        let mut list = div()
            .id("agent-usage-rows")
            .flex()
            .flex_col()
            .max_h(px(248.))
            .overflow_y_scroll()
            .mx(px(-8.));
        if lines.is_empty() {
            let waiting = machine.as_ref().is_some_and(|(m, _)| m.is_none()) && !by_model;
            list = list.child(
                div().px(px(8.)).pb(px(6.)).child(muted(
                    if waiting {
                        "Loading…"
                    } else {
                        "No recorded usage yet"
                    }
                    .into(),
                )),
            );
        }
        for (index, line) in lines.into_iter().enumerate() {
            let tone = series(index, &popup);
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .h(px(28.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .hover(|div| div.bg(theme.ink(0.04)))
                    .child(div().size(px(6.)).flex_none().rounded(px(2.)).bg(tone))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.5))
                            .text_color(if line.current {
                                theme.text
                            } else {
                                theme.text_muted
                            })
                            .child(SensitiveText::new(line.label)),
                    )
                    .child(
                        crate::dither_bar::dither_bar(
                            (line.cost.unwrap_or(0.) / top) as f32,
                            tone,
                            &popup,
                        )
                        .w(px(56.)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(56.))
                            .text_right()
                            .text_size(px(12.5))
                            .font_features(crate::typography::tabular())
                            .text_color(theme.text)
                            .child(SensitiveText::new(amount(line.cost))),
                    ),
            );
        }
        body = body.child(list);

        // Foot: machine time this billing period and the way to billing.
        let compute = machine
            .as_ref()
            .and_then(|(machine, _)| machine.as_ref().and_then(|m| m.compute.clone()))
            .or_else(|| report.compute.clone());
        let date = |value| {
            chrono::DateTime::from_timestamp_millis(value)
                .map(|time| time.format("%b %-d").to_string())
                .unwrap_or_default()
        };
        let estimated = compute.as_ref().is_some_and(|c| c.estimated_minutes > 0);
        let mut foot = div()
            .h(px(30.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(10.))
            .child(
                muted(match &compute {
                    Some(compute) => machine_minutes_line(compute, date),
                    None => "Estimated at published model rates".into(),
                })
                .id("agent-usage-machine-minutes")
                .when(estimated, |line| line.tip_above(ESTIMATE_TIP))
                .flex_1()
                .min_w_0()
                .truncate(),
            );
        if compute.is_some() {
            foot = foot.child(
                div()
                    .id("agent-usage-billing")
                    .text_size(px(11.))
                    .text_color(theme.text)
                    .cursor_pointer()
                    .hover(|div| div.underline())
                    .child("Billing →")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_agent_usage(cx);
                        this.open_settings(SettingsSection::Billing, cx);
                    })),
            );
        }
        frame.child(body).child(foot).into_any_element()
    }
}

const ESTIMATE_TIP: &str = "Includes today's time, estimated until billing settles it (daily)";

/// "47 machine min · Nov 19 – Dec 19", with "~" while part of it is estimated.
fn machine_minutes_line(
    compute: &zuse_protocol::usage::MachineMinutes,
    date: impl Fn(i64) -> String,
) -> String {
    format!(
        "{}{} machine min · {} – {}",
        if compute.estimated_minutes > 0 {
            "~"
        } else {
            ""
        },
        compute.shown_minutes(),
        date(compute.period_start),
        date(compute.period_end)
    )
}

fn series(index: usize, theme: &Theme) -> Hsla {
    zuse_viewport::dither::SHARE_COLORS
        .get(index)
        .map(|color| gpui::rgb(*color).into())
        .unwrap_or(theme.text_muted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use std::sync::{Arc, Mutex};

    /// Answers each cost request with the next amount; `None` fails it, and
    /// with nothing left it never answers.
    struct Costs(Mutex<std::collections::VecDeque<Option<f64>>>);
    #[async_trait::async_trait]
    impl zuse_rpc::RpcService for Costs {
        async fn handle(
            &self,
            method: &str,
            _: Value,
        ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
            if method != methods::CLOUD_AGENT_USAGE {
                return Err(zuse_rpc::RpcError::UnknownMethod(method.into()));
            }
            let next = self.0.lock().unwrap().pop_front();
            match next {
                Some(Some(cost)) => {
                    let report = ScopedSummary {
                        generated_at: chrono::Utc::now(),
                        summary: zuse_protocol::usage::Summary {
                            cost_usd: Some(cost),
                            ..Default::default()
                        },
                        partial: false,
                        by_day: Vec::new(),
                        by_model: Vec::new(),
                        by_funding: Vec::new(),
                        by_machine: Vec::new(),
                        by_chat: Vec::new(),
                        chat_machines: Default::default(),
                        compute: None,
                        team_minutes: None,
                    };
                    Ok(zuse_rpc::RpcReply::Value(json!({"data": report})))
                }
                Some(None) => Err(zuse_rpc::RpcError::Failed("no answer".into())),
                None => std::future::pending().await,
            }
        }
    }

    /// Staging, 2026-12-24: the cost read "$—" for a second when a computer
    /// updated itself, because its restarted software no longer lists the
    /// last completed turn. The amount of the same chat stays until a newer
    /// one is there, also when a request fails; another chat never shows it.
    #[gpui::test]
    fn a_chats_cost_stays_until_a_newer_one_is_there(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            gpui_base::init(cx);
            gpui_tokio::init_from_handle(cx, runtime.handle().clone());
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
            crate::history::init(
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                cx,
            );
            settings::init(Default::default(), dir.path(), cx);
        });
        let window = cx.add_window(|_, cx| {
            let state = cx.new(|_| AppState::new());
            let boot = EngineBootConfig {
                target: None,
                data_dir: dir.path().into(),
                ipc_port: 0,
                edge_url: "http://127.0.0.1:1".into(),
                edge_token: None,
                org_id: None,
                workos_client_id: None,
                default_harness: zuse_protocol::HarnessId::Mock,
            };
            Shell::new(state, boot, cx)
        });
        let costs = Arc::new(Costs(Mutex::new([Some(0.58)].into())));
        let engine =
            crate::state::EngineHandle::from_test_client(zuse_rpc::memory_client(costs.clone()));
        let chat = |thread: &str, turn: Option<&str>| {
            json!({"machineId":"computer","expectedAccountId":"owner",
                "expectedOrganizationId":null,"threadId":thread,"activity":[["session", turn]]})
        };
        let mut shown = |params: Value| {
            window
                .update(cx, |shell, _, cx| {
                    let method = methods::CLOUD_AGENT_USAGE;
                    let theme = Theme::default();
                    shell.agent_usage_button("chat", method, params, engine.clone(), &theme, cx);
                })
                .unwrap();
            for _ in 0..30 {
                cx.run_until_parked();
                runtime.block_on(tokio::task::yield_now());
            }
            window
                .read_with(cx, |shell, _| shell.agent_usage_cost("chat"))
                .unwrap()
        };
        assert_eq!(shown(chat("one", Some("turn-1"))), Some(0.58));
        // The restarted computer lists no completed turn; no answer yet.
        assert_eq!(shown(chat("one", None)), Some(0.58), "asked again");
        costs.0.lock().unwrap().push_back(None);
        assert_eq!(shown(chat("one", Some("turn-2"))), Some(0.58), "failed");
        costs.0.lock().unwrap().push_back(Some(0.61));
        assert_eq!(shown(chat("one", Some("turn-3"))), Some(0.61), "newer");
        assert_eq!(shown(chat("two", Some("turn-3"))), None, "another chat");
    }
}
