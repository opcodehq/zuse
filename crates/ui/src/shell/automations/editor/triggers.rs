//! The Triggers section (`automation-trigger-editor.tsx`): the Add menu with
//! GitHub / Schedule / Slack / Linear / Jira submenus, one card per trigger, and each
//! trigger family's fields.
use super::*;

/// Add-menu families with submenus.
const FAMILIES: &[&str] = &["github", "schedule", "slack", "linear", "jira"];
const PLAIN: &[&str] = &["webhook", "security_scan", "snapshot_build", "manual"];

fn same_menu(a: Option<Menu>, b: Menu) -> bool {
    match (a, b) {
        (Some(Menu::AddTrigger(_)), Menu::AddTrigger(_)) => true,
        (Some(a), b) => a == b,
        _ => false,
    }
}

impl Shell {
    /// Toggle a menu from its trigger, ignoring the click that follows the
    /// outside press which just closed it.
    pub(super) fn toggle_editor_menu(&mut self, menu: Menu, cx: &mut Context<Self>) {
        self.update_editor(cx, |e, _| {
            if same_menu(e.menu_closed, menu) {
                e.menu_closed = None;
                return;
            }
            e.menu_closed = None;
            e.menu = if same_menu(e.menu, menu) {
                None
            } else {
                Some(menu)
            };
        });
    }

    /// The outside-press handler for an open menu card.
    pub(super) fn dismiss_editor_menu(&mut self, cx: &mut Context<Self>) {
        if let Some(e) = self.automations.editor.as_mut()
            && e.menu.is_some()
        {
            e.menu_closed = e.menu.take();
            cx.notify();
        }
    }

    fn add_automation_trigger(&mut self, trigger: a::AutomationTrigger, cx: &mut Context<Self>) {
        let Some(e) = self.automations.editor.as_mut() else {
            return;
        };
        e.next_key += 1;
        let key = e.next_key;
        let mut subs = Vec::new();
        let draft = self.trigger_draft(key, &trigger, &mut subs, cx);
        if let Some(e) = self.automations.editor.as_mut() {
            e.config.triggers.push(trigger);
            e.triggers.push(draft);
            e._subscriptions.extend(subs);
            e.menu = None;
            e.menu_closed = None;
            e.error = None;
        }
        cx.notify();
    }

    fn remove_automation_trigger(&mut self, key: u64, cx: &mut Context<Self>) {
        self.update_editor(cx, |e, _| {
            if let Some(index) = e.trigger_index(key) {
                e.triggers.remove(index);
                e.config.triggers.remove(index);
            }
        });
    }

    /// Rewrite a trigger's inputs from its config (after a frequency change).
    fn sync_trigger_inputs(e: &Editor, index: usize, cx: &mut Context<Self>) {
        let (Some(d), Some(a::AutomationTrigger::Schedule { cron, once_at, .. })) =
            (e.triggers.get(index), e.config.triggers.get(index))
        else {
            return;
        };
        let form = f::schedule_form(cron, once_at.as_deref());
        let values = [
            (&d.minute, form.minute.to_string()),
            (&d.time, f::format_clock(form.hour, form.minute)),
            (&d.cron, cron.clone()),
            (
                &d.once,
                once_at
                    .as_deref()
                    .map(f::to_datetime_local)
                    .unwrap_or_default(),
            ),
        ];
        for (input, value) in values {
            input.update(cx, |input, cx| input.set_text(value, cx));
        }
    }

    pub(super) fn render_editor_triggers(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let editor = self.automations.editor.as_ref().unwrap();
        let add_open = matches!(editor.menu, Some(Menu::AddTrigger(_)));
        let triggers_error = editor.shown("triggers");
        let keys: Vec<u64> = editor.triggers.iter().map(|t| t.key).collect();

        let mut add = c::btn(
            theme,
            "automation-add-trigger",
            Variant::Ghost,
            Some(icons::PLUS),
            "Add",
        )
        .text_color(theme.text_muted)
        .relative()
        .on_click(
            cx.listener(|this, _, _, cx| this.toggle_editor_menu(Menu::AddTrigger(None), cx)),
        );
        if add_open {
            let card = self.render_add_trigger_menu(theme, cx);
            add = add.child(popover::anchored_menu_below_end(
                "automation-add-trigger-menu",
                card,
                None,
            ));
        }

        let mut section = c::section(theme, "Triggers", Some(add.into_any_element()));
        if keys.is_empty() {
            section = section.child(
                div()
                    .rounded(px(8.0))
                    .bg(theme.ink(0.03))
                    .px(px(12.0))
                    .py(px(12.0))
                    .text_color(theme.text_muted)
                    .child("Add a schedule, an event, or a manual trigger."),
            );
        } else {
            let mut list = div().flex().flex_col().gap(px(6.0));
            for (index, key) in keys.into_iter().enumerate() {
                list = list.child(self.render_trigger_card(theme, index, key, cx));
            }
            section = section.child(list);
        }
        section
            .when_some(triggers_error, |el, e| el.child(c::field_error(theme, e)))
            .into_any_element()
    }

    fn render_add_trigger_menu(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let theme = theme.for_popup();
        let open_sub = match self.automations.editor.as_ref().and_then(|e| e.menu) {
            Some(Menu::AddTrigger(sub)) => sub,
            _ => None,
        };
        let mut card = popover::popover_card(&theme)
            .w(px(208.0))
            .flex()
            .flex_col()
            .text_size(c::xs())
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.dismiss_editor_menu(cx)));
        for &family in FAMILIES {
            let id = SharedString::from(format!("automation-add-{family}"));
            let mut row = popover::menu_row(&theme, open_sub == Some(family), id.clone())
                .id(id)
                .relative()
                .h(px(28.0))
                .py(px(0.0))
                .gap(px(8.0))
                .text_size(c::xs())
                .child(c::trigger_icon(&theme, family, 14.0, theme.text_muted))
                .child(div().flex_1().child(f::trigger_label(family)))
                .child(
                    icon(icons::ALT_ARROW_RIGHT)
                        .size(px(12.0))
                        .text_color(theme.text_muted),
                )
                .on_mouse_move(cx.listener(move |this, _: &gpui::MouseMoveEvent, _, cx| {
                    this.open_add_submenu(family, cx);
                }))
                .on_click(cx.listener(move |this, _, _, cx| this.open_add_submenu(family, cx)));
            if open_sub == Some(family) {
                let sub = self.render_add_submenu(&theme, family, cx);
                row = row.child(popover::nested_menu(
                    format!("automation-add-{family}-submenu"),
                    sub,
                    true,
                ));
            }
            card = card.child(row);
        }
        for &kind in PLAIN {
            let id = SharedString::from(format!("automation-add-{kind}"));
            card = card.child(
                popover::menu_row(&theme, false, id.clone())
                    .id(id)
                    .h(px(28.0))
                    .py(px(0.0))
                    .gap(px(8.0))
                    .text_size(c::xs())
                    .on_mouse_move(cx.listener(move |this, _: &gpui::MouseMoveEvent, _, cx| {
                        if let Some(e) = this.automations.editor.as_mut()
                            && matches!(e.menu, Some(Menu::AddTrigger(Some(_))))
                        {
                            e.menu = Some(Menu::AddTrigger(None));
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.add_automation_trigger(f::new_trigger(kind), cx)
                    }))
                    .child(c::trigger_icon(&theme, kind, 14.0, theme.text_muted))
                    .child(f::trigger_label(kind)),
            );
        }
        card.into_any_element()
    }

    fn open_add_submenu(&mut self, family: &'static str, cx: &mut Context<Self>) {
        if let Some(e) = self.automations.editor.as_mut()
            && e.menu != Some(Menu::AddTrigger(Some(family)))
        {
            e.menu = Some(Menu::AddTrigger(Some(family)));
            cx.notify();
        }
    }

    fn render_add_submenu(
        &mut self,
        theme: &Theme,
        family: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let items: Vec<(String, a::AutomationTrigger)> = match family {
            "github" => f::GITHUB_EVENTS
                .iter()
                .map(|(event, label)| {
                    (
                        (*label).to_owned(),
                        a::AutomationTrigger::Github {
                            events: vec![(*event).to_owned()],
                            repositories: vec![],
                            actions: vec![],
                        },
                    )
                })
                .collect(),
            "schedule" => f::SCHEDULE_KINDS
                .iter()
                .map(|(kind, label)| ((*label).to_owned(), f::schedule_trigger(*kind)))
                .collect(),
            "linear" | "jira" => f::ISSUE_EVENTS
                .iter()
                .map(|(event, label)| {
                    let rules = f::new_issue_trigger(event);
                    let trigger = match family {
                        "linear" => a::AutomationTrigger::Linear(rules),
                        _ => a::AutomationTrigger::Jira(rules),
                    };
                    ((*label).to_owned(), trigger)
                })
                .collect(),
            _ => f::SLACK_EVENTS
                .iter()
                .map(|(event, label)| {
                    let mut trigger = f::new_trigger("slack");
                    if let a::AutomationTrigger::Slack { events, .. } = &mut trigger {
                        *events = vec![(*event).to_owned()];
                    }
                    ((*label).to_owned(), trigger)
                })
                .collect(),
        };
        let width = match family {
            "github" => 192.0,
            _ => 176.0,
        };
        let mut card = div()
            .w(px(width))
            .p(px(4.0))
            .flex()
            .flex_col()
            .text_size(c::xs())
            .text_color(theme.text);
        for (index, (label, trigger)) in items.into_iter().enumerate() {
            let id = SharedString::from(format!("automation-add-{family}-{index}"));
            card = card.child(
                popover::menu_row(theme, false, id.clone())
                    .id(id)
                    .h(px(28.0))
                    .py(px(0.0))
                    .text_size(c::xs())
                    // The press lands outside the parent card, which closes the
                    // menu first; act on press so the choice still applies.
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.add_automation_trigger(trigger.clone(), cx)
                        }),
                    )
                    .child(SharedString::from(label)),
            );
        }
        card.into_any_element()
    }

    fn render_trigger_card(
        &mut self,
        theme: &Theme,
        index: usize,
        key: u64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let editor = self.automations.editor.as_ref().unwrap();
        let trigger = editor.config.triggers[index].clone();
        let kind = f::trigger_kind(&trigger);
        let fields = self.render_trigger_fields(theme, index, key, &trigger, cx);
        div()
            .rounded(px(8.0))
            .bg(theme.ink(0.03))
            .px(px(12.0))
            .pt(px(6.0))
            .pb(px(12.0))
            .child(
                div()
                    .h(px(32.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(c::trigger_icon(theme, kind, 14.0, theme.text_muted))
                    .child(
                        div().min_w_0().flex_1().truncate().child(
                            div()
                                .flex()
                                .min_w_0()
                                .child(
                                    div()
                                        .flex_none()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .child(f::trigger_label(kind)),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(theme.text_muted)
                                        .child(SharedString::from(format!(
                                            " · {}",
                                            f::trigger_detail(&trigger)
                                        ))),
                                ),
                        ),
                    )
                    .child(
                        c::icon_btn(
                            theme,
                            SharedString::from(format!("automation-remove-trigger-{key}")),
                            icons::TRASH_BIN_MINIMALISTIC,
                            "Remove trigger",
                        )
                        .mr(px(-6.0))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.remove_automation_trigger(key, cx)
                        })),
                    ),
            )
            .child(div().mt(px(6.0)).child(fields))
            .into_any_element()
    }

    fn render_trigger_fields(
        &mut self,
        theme: &Theme,
        index: usize,
        key: u64,
        trigger: &a::AutomationTrigger,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match trigger {
            a::AutomationTrigger::Schedule { .. } => {
                self.render_schedule_fields(theme, index, key, trigger, cx)
            }
            a::AutomationTrigger::Github { events, .. } => {
                self.render_event_fields(theme, key, "github", events, cx)
            }
            a::AutomationTrigger::Slack {
                events,
                include_bot_messages,
                ..
            } => {
                let include = *include_bot_messages;
                let fields = self.render_event_fields(theme, key, "slack", events, cx);
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(fields)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(16.0))
                            .child(
                                div()
                                    .id(SharedString::from(format!("automation-bots-label-{key}")))
                                    .text_size(c::xs())
                                    .tooltip(w::text_tooltip(
                                        "Messages from Zuse itself are always ignored to prevent loops.",
                                    ))
                                    .child("Include other bots’ messages"),
                            )
                            .child(
                                c::switch(
                                    theme,
                                    format!("automation-bots-{key}"),
                                    include,
                                    "Include other bots’ messages",
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.update_editor(cx, |e, _| {
                                        if let Some(index) = e.trigger_index(key)
                                            && let a::AutomationTrigger::Slack {
                                                include_bot_messages,
                                                ..
                                            } = &mut e.config.triggers[index]
                                        {
                                            *include_bot_messages = !*include_bot_messages;
                                        }
                                    })
                                })),
                            ),
                    )
                    .into_any_element()
            }
            a::AutomationTrigger::Linear(rules) => {
                self.render_issue_fields(theme, key, "linear", rules, cx)
            }
            a::AutomationTrigger::Jira(rules) => {
                self.render_issue_fields(theme, key, "jira", rules, cx)
            }
            a::AutomationTrigger::Manual {} => div()
                .text_size(c::xxs())
                .text_color(theme.text_muted)
                .child("Runs only when you start it, or from the Zuse CLI.")
                .into_any_element(),
            _ => self.render_endpoint_fields(theme, cx),
        }
    }

    /// When a Linear or Jira issue starts a run, and what the run writes back
    /// on it.
    fn render_issue_fields(
        &mut self,
        theme: &Theme,
        key: u64,
        family: &'static str,
        rules: &zuse_protocol::issue_tracker::IssueTrigger,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fields = self.render_event_fields(theme, key, family, &rules.events, cx);
        let editor = self.automations.editor.as_ref().unwrap();
        let Some(index) = editor.trigger_index(key) else {
            return div().into_any_element();
        };
        let draft = &editor.triggers[index];
        let waits = |event: &str| rules.events.iter().any(|e| e == event);
        let input = |label: &'static str, input: &Entity<ComposerInput>| {
            div().flex_1().min_w_0().child(c::field(
                theme,
                label,
                c::input_frame(theme, input, false),
                None,
            ))
        };
        let missing = f::issue_error(rules).filter(|_| !rules.events.is_empty());
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(fields)
            .when(waits("labeled") || waits("status"), |el| {
                el.child(
                    div()
                        .flex()
                        .gap(px(10.0))
                        .when(waits("labeled"), |el| {
                            el.child(input("Labels", &draft.list_b))
                        })
                        .when(waits("status"), |el| {
                            el.child(input("Statuses", &draft.statuses))
                        }),
                )
            })
            .when(editor.attempted, |el| {
                el.when_some(missing, |el, text| el.child(c::field_error(theme, text)))
            })
            .child(
                div()
                    .flex()
                    .gap(px(10.0))
                    .child(input("Status when work starts", &draft.start_status))
                    .child(input(
                        "Status when a pull request opens",
                        &draft.review_status,
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(16.0))
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "automation-comment-label-{key}"
                            )))
                            .text_size(c::xs())
                            .tooltip(w::text_tooltip(
                                "Says when work starts and links the pull request.",
                            ))
                            .child("Comment on the issue"),
                    )
                    .child(
                        c::switch(
                            theme,
                            format!("automation-comment-{key}"),
                            rules.comment,
                            "Comment on the issue",
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.update_editor(cx, |e, _| {
                                if let Some(index) = e.trigger_index(key)
                                    && let a::AutomationTrigger::Linear(rules)
                                    | a::AutomationTrigger::Jira(rules) =
                                        &mut e.config.triggers[index]
                                {
                                    rules.comment = !rules.comment;
                                }
                            })
                        })),
                    ),
            )
            .into_any_element()
    }

    fn render_schedule_fields(
        &mut self,
        theme: &Theme,
        index: usize,
        key: u64,
        trigger: &a::AutomationTrigger,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let a::AutomationTrigger::Schedule { cron, once_at, .. } = trigger else {
            return div().into_any_element();
        };
        let editor = self.automations.editor.as_ref().unwrap();
        let draft = &editor.triggers[index];
        let form = super::schedule_form(trigger, draft.custom)
            .unwrap_or_else(|| f::schedule_form(cron, once_at.as_deref()));
        let (minute, time, once, cron_input, zone) = (
            draft.minute.clone(),
            draft.time.clone(),
            draft.once.clone(),
            draft.cron.clone(),
            draft.timezone.clone(),
        );
        let error = f::schedule_error(trigger);

        let kind_index = f::SCHEDULE_KINDS
            .iter()
            .position(|(kind, _)| *kind == form.kind)
            .unwrap_or(0);
        let frequency = self.editor_select(
            theme,
            format!("trigger-{key}-kind"),
            "Frequency",
            f::SCHEDULE_KINDS
                .iter()
                .map(|(_, label)| SelectOption::new(*label))
                .collect(),
            kind_index,
            move |this, choice, _, cx| {
                let Some((kind, _)) = f::SCHEDULE_KINDS.get(choice).copied() else {
                    return;
                };
                this.update_editor(cx, |e, cx| {
                    if let Some(index) = e.trigger_index(key) {
                        e.triggers[index].custom = kind == f::ScheduleKind::Custom;
                        e.config.triggers[index] =
                            set_schedule_kind(&e.config.triggers[index], kind);
                        Shell::sync_trigger_inputs(e, index, cx);
                    }
                })
            },
            cx,
        );
        let mut cells: Vec<AnyElement> =
            vec![c::field(theme, "Frequency", frequency, None).into_any_element()];
        if form.kind == f::ScheduleKind::Weekly {
            let day = self.editor_select(
                theme,
                format!("trigger-{key}-day"),
                "Day",
                f::WEEKDAYS.iter().map(|d| SelectOption::new(*d)).collect(),
                form.weekday as usize % 7,
                move |this, weekday, _, cx| {
                    this.update_editor(cx, |e, _| {
                        if let Some(index) = e.trigger_index(key)
                            && let a::AutomationTrigger::Schedule { cron, once_at, .. } =
                                &mut e.config.triggers[index]
                        {
                            let form = f::schedule_form(cron, once_at.as_deref());
                            *cron = f::preset_cron(f::ScheduleForm {
                                weekday: weekday as u32,
                                ..form
                            });
                        }
                    })
                },
                cx,
            );
            cells.push(c::field(theme, "Day", day, None).into_any_element());
        }
        match form.kind {
            f::ScheduleKind::Hourly => cells.push(
                c::field(
                    theme,
                    "Minute past the hour",
                    c::input_frame(theme, &minute, false),
                    None,
                )
                .into_any_element(),
            ),
            f::ScheduleKind::Daily | f::ScheduleKind::Weekly => cells.push(
                c::field(theme, "Time", c::input_frame(theme, &time, false), None)
                    .into_any_element(),
            ),
            f::ScheduleKind::Once => cells.push(
                c::field(
                    theme,
                    "Date and time",
                    c::input_frame(theme, &once, false),
                    None,
                )
                .into_any_element(),
            ),
            f::ScheduleKind::Custom => cells.push(
                c::field(
                    theme,
                    "Cron expression",
                    c::input_frame(theme, &cron_input, error.is_some())
                        .font_family(crate::typography::code_effective_family_name(cx)),
                    None,
                )
                .into_any_element(),
            ),
        }
        if form.kind != f::ScheduleKind::Once {
            cells.push(
                c::field(
                    theme,
                    "Timezone",
                    c::input_frame(theme, &zone, error.is_some()),
                    None,
                )
                .into_any_element(),
            );
        }
        while !cells.len().is_multiple_of(3) {
            cells.push(div().into_any_element());
        }
        let mut grid = div().flex().flex_col().gap(px(10.0));
        let mut cells = cells.into_iter();
        while let Some(first) = cells.next() {
            let mut row = div()
                .flex()
                .gap(px(10.0))
                .child(div().flex_1().min_w_0().child(first));
            for _ in 0..2 {
                if let Some(cell) = cells.next() {
                    row = row.child(div().flex_1().min_w_0().child(cell));
                }
            }
            grid = grid.child(row);
        }
        let status = match error {
            Some(error) => c::notice(theme, c::NoticeTone::Error, SharedString::from(error), None)
                .into_any_element(),
            None => {
                let text = match f::next_scheduled(trigger) {
                    Some(at) if form.kind == f::ScheduleKind::Once => {
                        format!("Next run {} in your local time", f::format_time(at))
                    }
                    Some(at) => format!("Next run {}", f::format_time(at)),
                    None => "This schedule has no upcoming runs.".into(),
                };
                div()
                    .text_size(c::xxs())
                    .text_color(theme.text_muted)
                    .child(SharedString::from(text))
                    .into_any_element()
            }
        };
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(grid)
            .child(status)
            .into_any_element()
    }

    /// GitHub, Slack, Linear and Jira: Events multi-select plus list inputs.
    fn render_event_fields(
        &mut self,
        theme: &Theme,
        key: u64,
        family: &'static str,
        events: &[String],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let editor = self.automations.editor.as_ref().unwrap();
        let Some(index) = editor.trigger_index(key) else {
            return div().into_any_element();
        };
        let draft = &editor.triggers[index];
        let (list_a, list_b) = (draft.list_a.clone(), draft.list_b.clone());
        let open = editor.menu == Some(Menu::Events(key));
        let options = f::events_of(family);
        let chosen: Vec<&str> = options
            .iter()
            .filter(|(id, _)| events.iter().any(|e| e == id))
            .map(|(_, label)| *label)
            .collect();
        let value = if chosen.is_empty() {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(theme.text_muted)
                .child("Choose events")
        } else {
            w::select_value(chosen.join(", "))
        };
        let mut trigger = w::select_trigger(theme, format!("automation-events-{key}"), open)
            .w_full()
            .h(px(28.0))
            .aria_label("Events")
            .child(value)
            .child(w::select_chevron(theme, open))
            .on_click(
                cx.listener(move |this, _, _, cx| this.toggle_editor_menu(Menu::Events(key), cx)),
            );
        if open {
            let popup = theme.for_popup();
            let mut card = w::select_menu(&popup)
                .w(px(200.0))
                .text_size(c::xs())
                .on_mouse_down_out(cx.listener(|this, _, _, cx| this.dismiss_editor_menu(cx)));
            for &(id, label) in options {
                let selected = events.iter().any(|e| e == id);
                let row_id = SharedString::from(format!("automation-events-{key}-{id}"));
                card = card.child(
                    w::select_row(&popup, false, false, row_id.clone())
                        .id(row_id)
                        .h(px(28.0))
                        .py(px(0.0))
                        .text_size(c::xs())
                        .role(gpui::Role::MenuItem)
                        .aria_toggled(if selected {
                            gpui::Toggled::True
                        } else {
                            gpui::Toggled::False
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.update_editor(cx, |e, _| {
                                let Some(index) = e.trigger_index(key) else {
                                    return;
                                };
                                let events = match &mut e.config.triggers[index] {
                                    a::AutomationTrigger::Github { events, .. }
                                    | a::AutomationTrigger::Slack { events, .. } => events,
                                    a::AutomationTrigger::Linear(rules)
                                    | a::AutomationTrigger::Jira(rules) => &mut rules.events,
                                    _ => return,
                                };
                                if let Some(at) = events.iter().position(|v| v == id) {
                                    events.remove(at);
                                } else {
                                    events.push(id.to_owned());
                                    // Keep the PR's option order.
                                    events.sort_by_key(|v| {
                                        options
                                            .iter()
                                            .position(|(o, _)| o == v)
                                            .unwrap_or(usize::MAX)
                                    });
                                }
                            })
                        }))
                        .child(div().flex_1().child(label))
                        .child(w::select_check(&popup, selected)),
                );
            }
            trigger = trigger.child(popover::anchored_menu_below(
                format!("automation-events-menu-{key}"),
                card.into_any_element(),
                None,
            ));
        }
        let (a_label, b_label) = match family {
            "github" => ("Repositories", Some("Actions")),
            // An issue trigger shows its labels only when it waits for one.
            "linear" => ("Team keys", None),
            "jira" => ("Project keys", None),
            _ => ("Channel IDs", Some("Keywords")),
        };
        let empty = events.is_empty();
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(c::field(theme, "Events", trigger, None)),
                    )
                    .child(div().flex_1().min_w_0().child(c::field(
                        theme,
                        a_label,
                        c::input_frame(theme, &list_a, false),
                        None,
                    )))
                    .when_some(b_label, |el, label| {
                        el.child(div().flex_1().min_w_0().child(c::field(
                            theme,
                            label,
                            c::input_frame(theme, &list_b, false),
                            None,
                        )))
                    }),
            )
            .when(empty, |el| {
                el.child(c::notice(
                    theme,
                    c::NoticeTone::Error,
                    "Choose at least one event.",
                    None,
                ))
            })
            .into_any_element()
    }

    /// Webhook / security scan / snapshot build: the endpoint URL and token.
    fn render_endpoint_fields(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let editor = self.automations.editor.as_ref().unwrap();
        let saved = editor.record.is_some();
        let reveal = editor.reveal_token;
        let Some((url, token)) = editor.hook.clone() else {
            let cloud = self.automations.capabilities["environment"] == "cloud";
            let code = |text: &'static str| {
                div()
                    .font_family(crate::typography::code_effective_family_name(cx))
                    .child(text)
            };
            let line = div()
                .flex()
                .flex_wrap()
                .text_size(c::xxs())
                .text_color(theme.text_muted);
            return if !cloud {
                line.child("Send events with ")
                    .child(code("zuse automation dispatch"))
                    .child(". Hosted endpoints are available in cloud workspaces.")
                    .into_any_element()
            } else if saved {
                line.child("Endpoint pending. You can also send events with ")
                    .child(code("zuse automation dispatch"))
                    .child(".")
                    .into_any_element()
            } else {
                line.child("The endpoint URL and token appear after you create this.")
                    .into_any_element()
            };
        };
        let mono = crate::typography::code_effective_family_name(cx);
        let readonly = |value: String| {
            div()
                .h(px(28.0))
                .flex_1()
                .min_w_0()
                .px(px(10.0))
                .rounded(px(7.0))
                .border_1()
                .border_color(theme.border)
                .bg(theme.ink(0.02))
                .flex()
                .items_center()
                .font_family(mono.clone())
                .text_size(c::xs())
                .child(div().min_w_0().truncate().child(SharedString::from(value)))
        };
        let copy = |id: &'static str, label: &'static str, value: String| {
            c::icon_btn(theme, id, icons::COPY, label).on_click(move |_, _, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(value.clone()))
            })
        };
        let shown_token = if reveal {
            token.clone()
        } else {
            "•".repeat(token.chars().count().clamp(12, 32))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(readonly(url.clone()))
                    .child(copy("automation-copy-url", "Copy endpoint URL", url)),
            )
            .child(
                div()
                    .id("automation-token-row")
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .tooltip(w::text_tooltip("Keep this token private."))
                    .child(readonly(shown_token))
                    .child(
                        c::btn(
                            theme,
                            "automation-token-reveal",
                            Variant::Ghost,
                            None,
                            if reveal { "Hide" } else { "Show" },
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.update_editor(cx, |e, _| e.reveal_token = !e.reveal_token)
                        })),
                    )
                    .child(copy("automation-copy-token", "Copy bearer token", token)),
            )
            .into_any_element()
    }
}
