//! An Intern's automations on its own page: what wakes it, what it asked to
//! add, and how the last run went. Its engine answers for them, so the calls
//! go where the Intern lives rather than through the Automations page.
use super::format as f;
use super::*;
use crate::composer::{ComposerInput, ComposerInputEvent};
use zuse_protocol::budget;
use zuse_protocol::control::INTERN_AUTOMATIONS;
use zuse_protocol::interns::Intern;
use zuse_protocol::methods;

const REFRESH: std::time::Duration = std::time::Duration::from_secs(15);
const CHECK_IN_CRON: &str = "0 * * * *";
const CHECK_IN_PROMPT: &str = "Check in on what's new across your Slack/Discord channels, open issues, and linked repositories (including GitHub PRs/CI if relevant to your job). Evaluate everything through your purpose and INSTRUCTIONS.md. Act on anything you can move forward, and post a short, concrete update or unblocker via intern_slack/intern_discord (in the right thread) only if you can genuinely add value — plain replies stay private. If nothing needs you, update your notes silently and stay quiet.";

#[derive(Default)]
pub(in crate::shell) struct InternAutomations {
    /// The Intern `rows` belong to.
    intern: Option<String>,
    rows: Option<Vec<a::InternAutomation>>,
    error: Option<String>,
    loading: bool,
    /// The rows are old enough to read again when next shown.
    stale: bool,
    pending: HashSet<String>,
    /// The automation shown expanded, with its review and switch.
    pub(in crate::shell) open: Option<String>,
    confirm_delete: Option<String>,
    /// The open automation's spend limits, a run and a day.
    limits: Option<LimitInputs>,
    /// The Intern's own daily limit; `None` until its computer answers.
    daily: Option<Option<i64>>,
    daily_input: Option<LimitInputs>,
}

/// Dollar fields for limits that are already saved, kept while they match.
struct LimitInputs {
    key: String,
    saved: Vec<Option<i64>>,
    inputs: Vec<Entity<ComposerInput>>,
    _subscriptions: Vec<Subscription>,
}
impl LimitInputs {
    fn new(key: &str, saved: Vec<Option<i64>>, cx: &mut Context<Shell>) -> Self {
        let mut subscriptions = Vec::new();
        let inputs = saved
            .iter()
            .map(|micros| {
                let input = cx.new(|cx| {
                    ComposerInput::new("No limit", cx)
                        .with_text_metrics(12.0, 18.0)
                        .with_single_line()
                });
                let text = super::editor::amount_text(*micros);
                input.update(cx, |input, cx| input.set_text(text, cx));
                subscriptions.push(
                    cx.subscribe(&input, |_, _, event: &ComposerInputEvent, cx| {
                        if matches!(event, ComposerInputEvent::Edited) {
                            cx.notify();
                        }
                    }),
                );
                input
            })
            .collect();
        Self {
            key: key.into(),
            saved,
            inputs,
            _subscriptions: subscriptions,
        }
    }
    /// The typed amounts, or `None` when one isn't an amount above zero.
    fn typed(&self, cx: &App) -> Option<Vec<Option<i64>>> {
        self.inputs
            .iter()
            .map(|input| {
                budget::parse_dollars(input.read(cx).text())
                    .ok()
                    .filter(|micros| *micros != Some(0))
            })
            .collect()
    }
}

/// Its fields in one line, with Save once something changed.
#[allow(clippy::too_many_arguments)]
fn limit_line(
    theme: &Theme,
    id: &str,
    label: &'static str,
    units: &[&'static str],
    limits: &LimitInputs,
    busy: bool,
    save: impl Fn(&mut Shell, Vec<Option<i64>>, &mut Context<Shell>) + 'static,
    cx: &mut Context<Shell>,
) -> gpui::Div {
    let typed = limits.typed(cx);
    let small = |color: gpui::Hsla, text: &'static str| {
        div()
            .flex_none()
            .text_size(crate::typography::ui_rems(12.0))
            .text_color(color)
            .child(text)
    };
    let mut row = line()
        .gap(px(6.0))
        .flex_wrap()
        .child(small(theme.text_muted, label).mr(px(6.0)));
    for (input, unit) in limits.inputs.iter().zip(units) {
        row = row
            .child(small(theme.text_faint, "$"))
            .child(
                div()
                    .w(px(72.0))
                    .child(controls::input_frame(theme, input, typed.is_none())),
            )
            .child(small(theme.text_faint, unit).mr(px(6.0)));
    }
    let Some(typed) = typed else {
        return row.child(small(theme.danger, "Enter an amount above $0."));
    };
    if typed == limits.saved {
        return row;
    }
    row.child(
        controls::btn(
            theme,
            SharedString::from(format!("{id}-save")),
            controls::Variant::Outline,
            None,
            "Save",
        )
        .when(busy, |b| b.opacity(0.5))
        .on_click(cx.listener(move |this, _, _, cx| save(this, typed.clone(), cx))),
    )
}

fn check_in() -> a::InternAutomationDraft {
    a::InternAutomationDraft {
        name: "Check-ins".into(),
        prompt: CHECK_IN_PROMPT.into(),
        description: String::new(),
        triggers: vec![a::AutomationTrigger::Schedule {
            cron: CHECK_IN_CRON.into(),
            timezone: f::local_timezone(),
            once_at: None,
        }],
        only_when_new: true,
        enabled: true,
    }
}

/// "Skipped, nothing new · Dec 15, 9:00 AM, $1.20 spent".
fn last_run(run: &a::AutomationRun) -> String {
    let (status, _) = f::run_status(run.status);
    let mut when = f::format_time(run.finished_at.or(run.started_at).unwrap_or(run.created_at));
    if let Some(spent) = run.spent_micros {
        when.push_str(&format!(", {} spent", budget::dollars(spent)));
    }
    match run.error.as_deref().filter(|e| !e.trim().is_empty()) {
        Some(error) => format!("{status} {when}. {error}"),
        None => format!("{status} {when}"),
    }
}

fn line() -> gpui::Div {
    div().min_h(px(32.0)).flex().items_center().gap(px(12.0))
}

fn name(theme: &Theme, text: String) -> gpui::Div {
    div()
        .text_size(crate::typography::ui_rems(12.5))
        .text_color(theme.text)
        .truncate()
        .child(text)
}

impl Shell {
    fn intern_automation_call(
        &mut self,
        intern: &Intern,
        action: a::InternAutomationAction,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Shell, anyhow::Result<serde_json::Value>, &mut Context<Shell>) + 'static,
    ) {
        let state = self.intern_state(cx);
        let Some(engine) = state.read(cx).engine().cloned() else {
            return;
        };
        let Ok(mut params) = serde_json::to_value(action) else {
            return;
        };
        params["internId"] = serde_json::json!(intern.id);
        params["targetDeviceId"] = serde_json::json!(intern.config.home_device_id);
        let own = self.state.read(cx);
        if let Some(cloud) = own
            .cloud_intern_workspaces
            .get(&intern.id)
            .and_then(|workspace| zuse_protocol::interns::CloudInternTarget::computer(workspace))
        {
            cloud.attach(
                &mut params,
                own.cloud_user_id(),
                own.cloud_organization_id(),
            );
        }
        cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(INTERN_AUTOMATIONS, params)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"));
            let _ = this.update(cx, |shell, cx| {
                done(shell, result, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Reads the Intern's daily limit, or saves `change`. An Intern on a cloud
    /// computer keeps it there; an older computer has none.
    fn intern_daily_limit(
        &mut self,
        intern: &Intern,
        change: Option<Option<i64>>,
        cx: &mut Context<Self>,
    ) {
        let cloud = &self.state.read(cx).cloud_intern_workspaces;
        if cloud.contains_key(&intern.id) {
            return;
        }
        let state = self.intern_state(cx);
        let Some(engine) = state.read(cx).engine().cloned() else {
            return;
        };
        let saving = change.is_some();
        let mut params = serde_json::json!({"targetDeviceId": intern.config.home_device_id});
        let method = match change {
            Some(micros) => {
                params["internId"] = serde_json::json!(intern.id);
                params["perDayMicros"] = serde_json::json!(micros);
                methods::INTERN_BUDGET_UPDATE
            }
            None => methods::BUDGETS,
        };
        let id = intern.id.clone();
        cx.spawn(async move |this, cx| {
            let result = engine.client().call(method, params).await;
            let _ = this.update(cx, |shell, cx| {
                match result
                    .map_err(|e| anyhow::anyhow!("{e}"))
                    .and_then(|v| Ok(serde_json::from_value::<budget::BudgetStatus>(v)?))
                {
                    Ok(status) => {
                        let ui = &mut shell.intern_ui.automations;
                        if ui.intern.as_deref() == Some(id.as_str()) {
                            ui.daily = Some(
                                status
                                    .interns
                                    .iter()
                                    .find(|row| row.id.as_deref() == Some(id.as_str()))
                                    .and_then(|row| row.limit_micros),
                            );
                        }
                    }
                    Err(error) if saving => crate::toast::error(
                        cx,
                        format!("Could not save the limit. {}", friendly(error)),
                    ),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Keeps the dollar fields in step with what is saved and open.
    fn sync_limit_inputs(&mut self, cx: &mut Context<Self>) {
        let ui = &self.intern_ui.automations;
        let open = ui.open.as_deref().and_then(|id| {
            let row = ui.rows.as_ref()?.iter().find(|r| r.automation.id == id)?;
            let limit = row.automation.config.spend_limit.unwrap_or_default();
            Some((
                id.to_owned(),
                vec![limit.per_run_micros, limit.per_day_micros],
            ))
        });
        let daily = ui
            .daily
            .zip(ui.intern.clone())
            .map(|(micros, id)| (id, vec![micros]));
        let current = |inputs: &Option<LimitInputs>, wanted: &Option<(String, _)>| match wanted {
            Some((key, saved)) => inputs
                .as_ref()
                .is_some_and(|i| i.key == *key && i.saved == *saved),
            None => inputs.is_none(),
        };
        if !current(&ui.limits, &open) {
            self.intern_ui.automations.limits =
                open.map(|(key, saved)| LimitInputs::new(&key, saved, cx));
        }
        if !current(&self.intern_ui.automations.daily_input, &daily) {
            self.intern_ui.automations.daily_input =
                daily.map(|(key, saved)| LimitInputs::new(&key, saved, cx));
        }
    }

    fn load_intern_automations(&mut self, intern: &Intern, cx: &mut Context<Self>) {
        let ui = &mut self.intern_ui.automations;
        if ui.loading {
            return;
        }
        ui.loading = true;
        ui.stale = false;
        self.intern_daily_limit(intern, None, cx);
        let id = intern.id.clone();
        // Reading a cloud computer keeps it awake, so only a visit or an
        // action reads it again.
        let refresh = !self
            .state
            .read(cx)
            .cloud_intern_workspaces
            .contains_key(&intern.id);
        self.intern_automation_call(
            intern,
            a::InternAutomationAction::List,
            cx,
            move |shell, result, cx| {
                let ui = &mut shell.intern_ui.automations;
                ui.loading = false;
                if ui.intern.as_deref() != Some(id.as_str()) {
                    return;
                }
                match result.and_then(|v| {
                    serde_json::from_value::<Vec<a::InternAutomation>>(v).map_err(Into::into)
                }) {
                    Ok(rows) => {
                        ui.rows = Some(rows);
                        ui.error = None;
                    }
                    // Keep the last good list; the next read tries again.
                    Err(error) => ui.error = Some(friendly(error)),
                }
                if refresh {
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(REFRESH).await;
                        let _ = this.update(cx, |shell, cx| {
                            shell.intern_ui.automations.stale = true;
                            cx.notify();
                        });
                    })
                    .detach();
                }
            },
        );
    }

    fn change_intern_automation(
        &mut self,
        intern: &Intern,
        key: &str,
        action: a::InternAutomationAction,
        failure: &'static str,
        cx: &mut Context<Self>,
    ) {
        if !self.intern_ui.automations.pending.insert(key.to_owned()) {
            return;
        }
        let key = key.to_owned();
        let target = intern.clone();
        self.intern_automation_call(intern, action, cx, move |shell, result, cx| {
            shell.intern_ui.automations.pending.remove(&key);
            if let Err(error) = result {
                crate::toast::error(cx, format!("{failure}. {}", friendly(error)));
            }
            shell.load_intern_automations(&target, cx);
        });
        cx.notify();
    }

    /// A "Created automation" row in the coordinator chat: show the
    /// Intern's Overview with that automation open, read fresh, so its
    /// review and switch are one click away. The same call for a local and
    /// a cloud Intern (`intern_automation_call` routes to where it lives).
    pub(in crate::shell) fn open_intern_automation(
        &mut self,
        automation_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(intern) = self.selected_intern(cx) else {
            return;
        };
        self.show_in_intern_panel(
            zuse_protocol::presentation::intern_panel::InternPage::Section(
                zuse_protocol::presentation::intern_panel::InternTab::Overview,
            ),
            cx,
        );
        let ui = &mut self.intern_ui.automations;
        if ui.intern.as_deref() != Some(intern.id.as_str()) {
            *ui = InternAutomations {
                intern: Some(intern.id.clone()),
                ..Default::default()
            };
        }
        ui.open = Some(automation_id.to_owned());
        // The list may predate the automation; asked for, so read it now
        // even where only a visit would wake the computer.
        self.load_intern_automations(&intern, cx);
        cx.notify();
    }

    /// The Automations section of an Intern's Overview.
    pub(in crate::shell) fn intern_automations_section(
        &mut self,
        intern: &Intern,
        snapshot: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.intern_ui.automations.intern.as_deref() != Some(intern.id.as_str()) {
            self.intern_ui.automations = InternAutomations {
                intern: Some(intern.id.clone()),
                ..Default::default()
            };
        }
        let ui = &self.intern_ui.automations;
        let unread = ui.rows.is_none() && ui.error.is_none();
        if (unread && !snapshot) || ui.stale {
            self.load_intern_automations(intern, cx);
        }
        self.sync_limit_inputs(cx);
        let ui = &self.intern_ui.automations;
        let muted = |text: String| {
            div()
                .text_size(crate::typography::ui_rems(12.0))
                .line_height(crate::typography::ui_rems(17.0))
                .text_color(theme.text_muted)
                .child(text)
        };
        let mut section = div()
            .debug_selector(|| "intern-automations".into())
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .text_size(crate::typography::ui_rems(11.0))
                    .text_color(theme.text_faint)
                    .child("Automations"),
            );
        let Some(rows) = ui.rows.clone() else {
            if let Some(error) = &ui.error {
                return section.child(muted(error.clone())).into_any_element();
            }
            if ui.loading || !snapshot {
                return section.child(muted("Loading…".into())).into_any_element();
            }
            // Its computer is asleep, and looking shouldn't wake it.
            let target = intern.clone();
            return section
                .child(
                    div().flex().child(
                        controls::btn(
                            theme,
                            "intern-automations-show",
                            controls::Variant::Outline,
                            None,
                            "Show",
                        )
                        .tooltip(crate::settings::widgets::text_tooltip(
                            "Wakes this Intern's computer",
                        ))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.load_intern_automations(&target, cx);
                            cx.notify();
                        })),
                    ),
                )
                .into_any_element();
        };
        if !rows.iter().any(|r| r.automation.config.only_when_new) {
            let target = intern.clone();
            let busy = self.intern_ui.automations.pending.contains("check-in");
            section = section.child(
                line()
                    .child(
                        div()
                            .id("intern-check-ins-name")
                            .flex_1()
                            .min_w_0()
                            .child(name(theme, "Check-ins".into()))
                            .tooltip(crate::settings::widgets::text_tooltip(
                                "Looks at Slack, Discord and open issues every hour. Skips when nothing is new.",
                            )),
                    )
                    .child(
                        controls::switch(theme, "intern-check-ins", busy, "Check-ins")
                            .debug_selector(|| "intern-check-ins".into())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.change_intern_automation(
                                    &target,
                                    "check-in",
                                    a::InternAutomationAction::Save {
                                        id: None,
                                        expected_revision: None,
                                        automation: check_in(),
                                    },
                                    "Could not turn on check-ins",
                                    cx,
                                );
                            })),
                    ),
            );
        }
        // Check-ins keep the first place whether or not they are on.
        let (check_ins, others): (Vec<_>, Vec<_>) = rows
            .iter()
            .partition(|r| r.automation.config.only_when_new && !r.automation.needs_approval);
        for row in check_ins.into_iter().chain(others) {
            section = section.child(self.intern_automation_row(intern, row, theme, cx));
        }
        if let Some(limits) = &self.intern_ui.automations.daily_input {
            let target = intern.clone();
            section = section.child(
                limit_line(
                    theme,
                    "intern-daily-limit",
                    "Spend limit",
                    &["a day"],
                    limits,
                    false,
                    move |this, typed, cx| this.intern_daily_limit(&target, Some(typed[0]), cx),
                    cx,
                )
                .id("intern-daily-limit")
                .tooltip(crate::settings::widgets::text_tooltip(
                    "Estimated from tokens at published prices, for everything this Intern does. When it's reached, new work waits until tomorrow.",
                )),
            );
        }
        section.into_any_element()
    }

    fn intern_automation_row(
        &self,
        intern: &Intern,
        row: &a::InternAutomation,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let record = &row.automation;
        let config = &record.config;
        let id = record.id.clone();
        let ui = &self.intern_ui.automations;
        let open = ui.open.as_deref() == Some(id.as_str());
        let busy = ui.pending.contains(&id);
        let small = |color: gpui::Hsla, text: String| {
            div()
                .text_size(crate::typography::ui_rems(12.0))
                .line_height(crate::typography::ui_rems(17.0))
                .text_color(color)
                .child(text)
        };
        let set = |enabled: bool| {
            let target = intern.clone();
            let (id, revision) = (id.clone(), record.revision);
            cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                this.change_intern_automation(
                    &target,
                    &id,
                    a::InternAutomationAction::SetEnabled {
                        id: id.clone(),
                        expected_revision: revision,
                        enabled,
                    },
                    if enabled {
                        "Could not turn on the automation"
                    } else {
                        "Could not pause the automation"
                    },
                    cx,
                );
            })
        };
        let toggle = |id: &str| {
            let id = id.to_owned();
            cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                let ui = &mut this.intern_ui.automations;
                ui.confirm_delete = None;
                ui.open = (ui.open.as_deref() != Some(id.as_str())).then(|| id.clone());
                cx.notify();
            })
        };
        // What it would do has to be read before it can be turned on.
        let control = if !record.needs_approval {
            Some(
                controls::switch(
                    theme,
                    format!("intern-automation-switch-{id}"),
                    config.enabled != busy,
                    config.name.clone(),
                )
                .on_click(set(!config.enabled))
                .into_any_element(),
            )
        } else if !open {
            Some(
                controls::btn(
                    theme,
                    SharedString::from(format!("intern-automation-review-{id}")),
                    controls::Variant::Outline,
                    None,
                    "Review",
                )
                .on_click(toggle(&id))
                .into_any_element(),
            )
        } else {
            None
        };
        let paused = record.paused_reason.as_ref().filter(|_| !config.enabled);
        let note = if record.needs_approval || open {
            None
        } else if paused.is_some() {
            Some(small(theme.danger, "Paused".into()))
        } else {
            Some(small(theme.text_faint, f::short_triggers(&config.triggers)))
        };
        let head = div()
            .id(SharedString::from(format!("intern-automation-{id}")))
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(config.name.clone()))
            .aria_expanded(open)
            .tab_index(0)
            .cursor_pointer()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(12.0))
            .on_click(toggle(&id))
            .child(name(theme, config.name.clone()).flex_1().min_w_0())
            .children(note.map(|note| note.flex_none().max_w(px(140.0)).truncate()));
        let mut view = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .when(open, |d| d.pb(px(10.0)))
            .child(line().child(head).children(control));
        if open {
            let mut when = f::describe_triggers(&config.triggers);
            if let Some(run) = row.last_run.as_ref() {
                when = format!("{when} · {}", last_run(run));
            }
            view = view
                .child(small(theme.text_muted, config.prompt.clone()))
                .child(small(theme.text_faint, when))
                .children(paused.map(|reason| small(theme.danger, reason.clone())));
            if let Some(limits) = ui.limits.as_ref().filter(|limits| limits.key == id) {
                let target = intern.clone();
                let (limited, revision) = (id.clone(), record.revision);
                view = view.child(limit_line(
                    theme,
                    "intern-automation-limit",
                    "Spend limit",
                    &["a run", "a day"],
                    limits,
                    busy,
                    move |this, typed, cx| {
                        let limit = a::AutomationSpendLimit {
                            per_run_micros: typed[0],
                            per_day_micros: typed[1],
                        };
                        this.change_intern_automation(
                            &target,
                            &limited,
                            a::InternAutomationAction::SetSpendLimit {
                                id: limited.clone(),
                                expected_revision: revision,
                                spend_limit: (limit != Default::default()).then_some(limit),
                            },
                            "Could not save the limit",
                            cx,
                        );
                    },
                    cx,
                ));
            }
            let mut actions = div().flex().items_center().gap(px(6.0));
            if record.needs_approval {
                actions = actions.child(
                    controls::btn(
                        theme,
                        SharedString::from(format!("intern-automation-approve-{id}")),
                        controls::Variant::Primary,
                        None,
                        "Turn on",
                    )
                    .when(busy, |d| d.opacity(0.5))
                    .on_click(set(true)),
                );
            }
            if config.enabled {
                let target = intern.clone();
                let run = id.clone();
                actions = actions.child(
                    controls::btn(
                        theme,
                        SharedString::from(format!("intern-automation-run-{id}")),
                        controls::Variant::Outline,
                        None,
                        "Run now",
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change_intern_automation(
                            &target,
                            &run,
                            a::InternAutomationAction::Run {
                                id: run.clone(),
                                request_id: uuid::Uuid::new_v4().to_string(),
                            },
                            "Could not start the run",
                            cx,
                        );
                    })),
                );
            }
            let sure = ui.confirm_delete.as_deref() == Some(id.as_str());
            let target = intern.clone();
            let delete = id.clone();
            actions = actions.child(
                controls::btn(
                    theme,
                    SharedString::from(format!("intern-automation-delete-{id}")),
                    if sure {
                        controls::Variant::Destructive
                    } else {
                        controls::Variant::Ghost
                    },
                    None,
                    if sure { "Delete for good" } else { "Delete" },
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let ui = &mut this.intern_ui.automations;
                    if ui.confirm_delete.as_deref() != Some(delete.as_str()) {
                        ui.confirm_delete = Some(delete.clone());
                        cx.notify();
                        return;
                    }
                    ui.confirm_delete = None;
                    this.change_intern_automation(
                        &target,
                        &delete,
                        a::InternAutomationAction::Delete { id: delete.clone() },
                        "Could not delete the automation",
                        cx,
                    );
                })),
            );
            view = view.child(actions);
        }
        view.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_check_in_reads_as_people_say_it() {
        let draft = check_in();
        assert_eq!(f::describe_triggers(&draft.triggers), "Every hour at :00");
        assert!(draft.only_when_new && draft.enabled);
        zuse_automations::schedule::next(&draft.triggers[0], 0).unwrap();
    }
}
