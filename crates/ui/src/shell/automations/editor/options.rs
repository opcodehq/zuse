//! "More options" (`automation-editor-sections.tsx`): Notifications, Limits,
//! and Execution, collapsed by default. The project picker lives at the top
//! of the editor's settings grid instead. The PR's MCP
//! servers, metadata, child-session, run-as and network rows have no
//! counterpart in this automation contract and are not shown.
use super::*;

fn group(theme: &Theme, title: &str) -> gpui::Div {
    div().flex().flex_col().gap(px(8.0)).child(
        div()
            .text_size(c::xxs())
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.text_muted)
            .child(SharedString::from(title.to_owned())),
    )
}

fn muted(theme: &Theme, text: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(c::xxs())
        .text_color(theme.text_muted)
        .child(text.into())
}

impl Shell {
    fn add_automation_notification(
        &mut self,
        channel: a::NotificationChannel,
        cx: &mut Context<Self>,
    ) {
        let Some(e) = self.automations.editor.as_mut() else {
            return;
        };
        e.next_key += 1;
        let key = e.next_key;
        let notification = a::AutomationNotification {
            channel,
            destination: String::new(),
        };
        let mut subs = Vec::new();
        let draft = self.notification_draft(key, &notification, &mut subs, cx);
        if let Some(e) = self.automations.editor.as_mut() {
            e.config.notifications.push(notification);
            e.notifications.push(draft);
            e._subscriptions.extend(subs);
            e.menu = None;
            e.menu_closed = None;
        }
        cx.notify();
    }

    pub(super) fn render_editor_options(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let editor = self.automations.editor.as_ref().unwrap();
        let errors_shown = ["rateLimit", "queue", "spendLimit"]
            .iter()
            .any(|k| editor.shown(k).is_some())
            || (0..editor.config.notifications.len())
                .any(|i| editor.shown(&format!("notification-{i}")).is_some());
        let open = editor.more_open || errors_shown;
        let text = theme.text;
        let toggle = div()
            .id("automation-more-options")
            .h(px(28.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .self_start()
            .rounded(px(6.0))
            .cursor_pointer()
            .text_size(c::xs())
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.text_muted)
            .hover(move |s| s.text_color(text))
            .role(gpui::Role::Button)
            .aria_expanded(open)
            .child("More options")
            .child(
                icon(if open {
                    icons::ALT_ARROW_UP
                } else {
                    icons::ALT_ARROW_DOWN
                })
                .size(px(14.0))
                .text_color(theme.text_muted),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.update_editor(cx, |e, _| e.more_open = !open)
            }));
        if !open {
            return div().child(toggle).into_any_element();
        }
        let general = self.render_options_general(theme, cx);
        let limits = self.render_options_limits(theme, cx);
        let editor = self.automations.editor.as_ref().unwrap();
        let execution = if editor.config.cloud_machine.is_some() {
            "Each run starts a new cloud agent as you."
        } else if self.automations.capabilities["environment"] == "cloud" {
            "Runs as you in this cloud workspace."
        } else {
            "Runs as you on this computer."
        };
        div()
            .flex()
            .flex_col()
            .child(toggle)
            .child(
                div()
                    .pt(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(24.0))
                    .child(general)
                    .child(limits)
                    .child(group(theme, "Execution").child(muted(
                        theme,
                        format!("{execution} Network access isn’t restricted."),
                    ))),
            )
            .into_any_element()
    }

    /// The project picker, shown first in the editor's settings grid. Locked
    /// once saved: an automation belongs to one project.
    pub(super) fn render_editor_project(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let editor = self.automations.editor.as_ref().unwrap();
        let project = editor.config.project_id.clone();
        let device = editor.device.clone();
        let locked = editor.record.is_some();
        let host = editor.host.clone();
        let state = self.automation_picker_state(&host, cx);
        let projects: Vec<(String, String)> = state
            .read(cx)
            .spaces
            .iter()
            .filter(|s| s.device_id == device)
            .map(|s| {
                (
                    s.id.clone(),
                    s.name.clone().unwrap_or_else(|| {
                        std::path::Path::new(&s.path)
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| s.path.clone())
                    }),
                )
            })
            .collect();
        let selected = projects.iter().position(|(id, _)| *id == project);
        match selected {
            Some(selected) if !locked && projects.len() > 1 => self.editor_select(
                theme,
                "project".into(),
                "Project",
                projects
                    .iter()
                    .map(|(_, name)| SelectOption::new(name.clone()))
                    .collect(),
                selected,
                move |this, index, _, cx| {
                    let Some((id, _)) = projects.get(index).cloned() else {
                        return;
                    };
                    this.update_editor(cx, |e, _| {
                        e.project = id.clone();
                        e.config.project_id = id;
                        e.config.session_id = None;
                        e.config.intern_id = None;
                    })
                },
                cx,
            ),
            Some(selected) => disabled_select(theme, &projects[selected].1),
            None => disabled_select(theme, "Unknown project"),
        }
    }

    fn render_options_general(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let editor = self.automations.editor.as_ref().unwrap();
        let notify_open = editor.menu == Some(Menu::Notify);
        let notifications: Vec<(
            u64,
            a::NotificationChannel,
            Entity<ComposerInput>,
            Option<String>,
        )> = editor
            .notifications
            .iter()
            .enumerate()
            .map(|(i, d)| {
                (
                    d.key,
                    editor.config.notifications[i].channel,
                    d.input.clone(),
                    editor.shown(&format!("notification-{i}")),
                )
            })
            .collect();
        let capabilities = &self.automations.capabilities;
        let email = capabilities["emailNotifications"] == true;
        let slack = capabilities["slackNotifications"] == true;
        let mut add = c::btn(
            theme,
            "automation-add-notification",
            Variant::Ghost,
            Some(icons::PLUS),
            "Add",
        )
        .mr(px(-8.0))
        .px(px(8.0))
        .text_color(theme.text_muted)
        .relative()
        .on_click(cx.listener(|this, _, _, cx| this.toggle_editor_menu(Menu::Notify, cx)));
        if notify_open {
            let popup = theme.for_popup();
            let item = |id: &'static str,
                        enabled: bool,
                        glyph: AnyElement,
                        title: &'static str,
                        note: &'static str| {
                popover::menu_row(&popup, false, id)
                    .id(id)
                    .items_start()
                    .gap(px(8.0))
                    .py(px(6.0))
                    .text_size(c::xs())
                    .when(!enabled, |row| row.opacity(0.5).cursor_default())
                    .child(div().mt(px(1.0)).child(glyph))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().child(title))
                            .when(!enabled, |el| el.child(muted(&popup, note))),
                    )
            };
            let card = popover::popover_card(&popup)
                .w(px(280.0))
                .flex()
                .flex_col()
                .on_mouse_down_out(cx.listener(|this, _, _, cx| this.dismiss_editor_menu(cx)))
                .child(
                    item(
                        "automation-notify-email",
                        email,
                        icon(icons::AUTOMATION_MAIL)
                            .size(px(14.0))
                            .text_color(popup.text_muted)
                            .into_any_element(),
                        "Email",
                        "Email delivery isn’t set up on this server.",
                    )
                    .when(email, |row| {
                        row.on_click(cx.listener(|this, _, _, cx| {
                            this.add_automation_notification(a::NotificationChannel::Email, cx)
                        }))
                    }),
                )
                .child(
                    item(
                        "automation-notify-slack",
                        slack,
                        c::trigger_icon(&popup, "slack", 14.0, popup.text_muted),
                        "Slack channel",
                        "Cloud workspaces with Slack only.",
                    )
                    .when(slack, |row| {
                        row.on_click(cx.listener(|this, _, _, cx| {
                            this.add_automation_notification(a::NotificationChannel::Slack, cx)
                        }))
                    }),
                );
            add = add.child(popover::anchored_menu_below_end(
                "automation-notify-menu",
                card.into_any_element(),
                None,
            ));
        }

        let mut out = group(theme, "Notifications").child(c::row(
            theme,
            "Notify when a run finishes",
            None,
            add,
        ));
        for (key, channel, input, error) in notifications {
            let glyph = match channel {
                a::NotificationChannel::Email => icon(icons::AUTOMATION_MAIL)
                    .size(px(14.0))
                    .text_color(theme.text_muted)
                    .into_any_element(),
                a::NotificationChannel::Slack => {
                    c::trigger_icon(theme, "slack", 14.0, theme.text_muted)
                }
            };
            out = out.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(glyph)
                            .child(div().flex_1().min_w_0().child(c::input_frame(
                                theme,
                                &input,
                                error.is_some(),
                            )))
                            .child(
                                c::icon_btn(
                                    theme,
                                    SharedString::from(format!(
                                        "automation-remove-notification-{key}"
                                    )),
                                    icons::TRASH_BIN_MINIMALISTIC,
                                    "Remove notification",
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.update_editor(cx, |e, _| {
                                            if let Some(i) =
                                                e.notifications.iter().position(|n| n.key == key)
                                            {
                                                e.notifications.remove(i);
                                                e.config.notifications.remove(i);
                                            }
                                        })
                                    },
                                )),
                            ),
                    )
                    .when_some(error, |el, e| el.child(c::field_error(theme, e))),
            );
        }
        out.into_any_element()
    }

    fn render_options_limits(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let editor = self.automations.editor.as_ref().unwrap();
        let rate = editor.rate.clone();
        let concurrency = editor.concurrency.clone();
        let rate_error = editor.shown("rateLimit");
        let queue_error = editor.shown("queue");
        let spend_error = editor.shown("spendLimit");
        let cloud = editor.config.cloud_machine.is_some();
        let limited = editor.config.spend_limit.is_some() && !cloud;
        let spend = [
            (editor.spend_per_run.clone(), "a run"),
            (editor.spend_per_day.clone(), "a day"),
        ];
        let window = editor.config.rate_limit.window_seconds;
        let queue = editor.config.queue.enabled;
        let mut windows: Vec<(i64, String)> = f::RATE_WINDOWS
            .iter()
            .map(|(s, l)| (*s, (*l).to_owned()))
            .collect();
        if !windows.iter().any(|(s, _)| *s == window) {
            windows.push((window, format!("{window}s")));
        }
        let selected = windows.iter().position(|(s, _)| *s == window).unwrap_or(0);
        let window_select = self.editor_select_sized(
            theme,
            "rate-window".into(),
            "Rate limit window",
            windows
                .iter()
                .map(|(_, l)| SelectOption::new(l.clone()))
                .collect(),
            selected,
            120.0,
            move |this, index, _, cx| {
                if let Some((seconds, _)) = windows.get(index).cloned() {
                    this.update_editor(cx, move |e, _| {
                        e.config.rate_limit.window_seconds = seconds
                    });
                }
            },
            cx,
        );
        group(theme, "Limits")
            .child(c::row(
                theme,
                "Spend limit",
                None,
                if cloud {
                    muted(theme, "Cloud runs follow the workspace's budgets.")
                } else {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .children(spend.map(|(input, unit)| {
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(div().text_color(theme.text_muted).child("$"))
                                .child(div().w(px(76.0)).child(c::input_frame(
                                    theme,
                                    &input,
                                    spend_error.is_some(),
                                )))
                                .child(div().text_color(theme.text_muted).child(unit))
                        }))
                },
            ))
            .when_some(spend_error.clone(), |el, e| {
                el.child(c::field_error(theme, e))
            })
            .when(limited, |el| {
                el.child(muted(
                    theme,
                    "Estimated from tokens at published prices. A run that reaches it stops, and the automation turns off.",
                ))
            })
            .child(c::row(
                theme,
                "Max runs",
                None,
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().w(px(64.0)).child(c::input_frame(
                        theme,
                        &rate,
                        rate_error.is_some(),
                    )))
                    .child(div().text_color(theme.text_muted).child("per"))
                    .child(div().w(px(96.0)).child(window_select)),
            ))
            .when_some(rate_error, |el, e| el.child(c::field_error(theme, e)))
            .child(c::row(
                theme,
                "Runs at once",
                None,
                div()
                    .w(px(64.0))
                    .child(c::input_frame(theme, &concurrency, queue_error.is_some())),
            ))
            .when_some(queue_error, |el, e| el.child(c::field_error(theme, e)))
            .child(c::row(
                theme,
                "Queue events while busy",
                None,
                c::switch(theme, "automation-queue", queue, "Queue events while busy").on_click(
                    cx.listener(|this, _, _, cx| {
                        this.update_editor(cx, |e, _| {
                            e.config.queue.enabled = !e.config.queue.enabled
                        })
                    }),
                ),
            ))
            .into_any_element()
    }
}
