//! Compact attached composer notices and explicit recovery actions.
use super::*;
use crate::localization::message as tr;
use crate::{
    assets::icon,
    shell::{BORDER, FAINT, MUTED, TEXT, column, control, icon_button, label, row},
};
use zuse_i18n::messages as msg;

fn show_preparation_step(status: &Value, step: &crate::cloud::preparation::Step) -> bool {
    !(status["state"] == "ready"
        && step.state == crate::cloud::preparation::StepState::Pending
        && status["preparation"][step.key]["state"].is_null())
}

impl WorkspaceView {
    fn latest_provider_alert(&self) -> Option<(String, String)> {
        if self.is_working() {
            return None;
        }
        let entry = self
            .messages
            .iter()
            .rev()
            .find(|m| m.role == zuse_model::MessageRole::Assistant)?;
        entry.parts.iter().rev().find_map(|part| match part {
            zuse_model::MessagePart::Error { id, message } => {
                let key = format!("{}:{id}", entry.id);
                (!self.dismissed_alerts.contains(&key)).then(|| (key, message.clone()))
            }
            _ => None,
        })
    }
    fn restore_provider_message(
        &mut self,
        key: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.queue_edit.is_some()
            || !self.input.read(cx).value(cx).is_empty()
            || !self.attachments.is_empty()
        {
            self.error =
                Some("Keep or clear the current draft before restoring this message.".into());
            cx.notify();
            return;
        }
        let text = self
            .messages
            .iter()
            .rev()
            .find(|m| m.role == zuse_model::MessageRole::User)
            .map(|entry| {
                entry
                    .parts
                    .iter()
                    .filter_map(|part| match part {
                        zuse_model::MessagePart::Text { text, .. } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            });
        if let Some(text) = text {
            let parsed = zuse_protocol::message_attachments::parse(&text);
            self.attachments = parsed
                .attachments
                .into_iter()
                .map(|a| json!({"path":a.path,"name":a.name}))
                .collect();
            self.input
                .update(cx, |input, cx| input.set_value(parsed.text, cx));
            self.dismissed_alerts.insert(key);
            self.sync_previews(true, cx);
            window.focus(&self.input.focus_handle(cx), cx);
            cx.notify();
        }
    }
    pub(crate) fn cloud_preparation_progress(&self) -> crate::cloud::preparation::Progress {
        let waiting = self.cloud_awaiting_response();
        let mut progress = crate::cloud::preparation::progress(&self.cloud.guest_status, waiting);
        // Shown only because of a message: the line is what its record says.
        if waiting
            && !crate::cloud::preparation::progress(&self.cloud.guest_status, false).visible
            && let Some((line, busy)) = self.cloud_activity()
        {
            progress.title = line.into();
            progress.busy &= busy;
        }
        progress
    }
    pub(super) fn has_composer_notices(&self) -> bool {
        (!self.connected && !self.cloud.guest && !self.cloud.mode)
            || (self.cloud.guest
                && (self.cloud.guest_status["state"] != "ready"
                    || self.cloud_preparation_progress().visible))
            || self.transcript_state.notice.is_some()
            || self.error.is_some()
            || self.latest_provider_alert().is_some()
            || self.connection_notice.is_some()
            || !self.uncertain_drafts.is_empty()
            || self.is_working()
            || self.provider_update_notice()
            || self.has_cloud_creation_notice()
            || self.cloud_ended_badly().is_some()
            || self.cloud_held_notice().is_some()
            || self.cloud_read_refused().is_some()
    }
    /// Under a message that ended and that no transcript holds: why, its
    /// reference, and what can still be done about it.
    pub(super) fn unrun_reason(
        &self,
        message: &str,
        unrun: crate::cloud::messages::Unrun,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let blocked = self.queue_action_blocked();
        let acts = self.queue_acts();
        let said = format!("{}. {}", unrun.title, unrun.next);
        let button = |name: &str, text: &'static str| {
            control(SharedString::from(format!("{name}-{message}")), text)
        };
        let (retry, dismiss) = (message.to_owned(), message.to_owned());
        column()
            .id(SharedString::from(format!("message-ended-{message}")))
            .role(Role::Status)
            .items_end()
            .gap_1()
            .child(label(said.clone()).text_size(px(11.)))
            .child(
                row()
                    .gap_2()
                    .when(unrun.can_retry && acts, |view| {
                        view.child(
                            button("cloud-message-retry", "Retry")
                                .when(blocked, |view| view.opacity(0.35))
                                .when(!blocked, |view| {
                                    view.on_click(cx.listener(move |this, _, _, cx| {
                                        this.retry_cloud_message(&retry, cx)
                                    }))
                                }),
                        )
                    })
                    .when(unrun.can_dismiss && acts, |view| {
                        view.child(
                            button("cloud-message-dismiss", "Dismiss")
                                .when(blocked, |view| view.opacity(0.35))
                                .when(!blocked, |view| {
                                    view.on_click(cx.listener(move |this, _, _, cx| {
                                        this.dismiss_cloud_message(&dismiss, cx)
                                    }))
                                }),
                        )
                    })
                    .child(
                        button("cloud-message-copy", "Copy").on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(said.clone()))
                        }),
                    ),
            )
            .into_any_element()
    }
    pub(super) fn composer_notices(&self, cx: &mut Context<Self>) -> AnyElement {
        let alert = self
            .error
            .as_ref()
            .map(|error| (format!("local:{error}"), error.clone(), true))
            .or_else(|| {
                self.latest_provider_alert()
                    .map(|(id, text)| (id, text, false))
            });
        let mut view = column().w_full();
        if let Some((message, interrupted, can_retry)) = self.cloud_ended_badly() {
            let blocked = self.queue_action_blocked();
            let (retry, dismiss) = (message.clone(), message);
            view = view.child(
                row()
                    .id("cloud-message-ended")
                    .role(Role::Status)
                    .min_h(px(38.))
                    .px_3()
                    .gap_2()
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .child(label(if interrupted {
                                "Your message was interrupted"
                            } else {
                                "Your message failed"
                            }))
                            .child(
                                label(if interrupted {
                                    "It may have done some of its work. Retry continues it."
                                } else {
                                    "Retry runs it again."
                                })
                                .text_size(px(11.)),
                            ),
                    )
                    .when(can_retry && self.queue_acts(), |view| {
                        view.child(
                            control("cloud-message-retry", "Retry")
                                .when(blocked, |view| view.opacity(0.35))
                                .when(!blocked, |view| {
                                    view.on_click(cx.listener(move |this, _, _, cx| {
                                        this.retry_cloud_message(&retry, cx)
                                    }))
                                }),
                        )
                    })
                    .when(self.queue_acts(), |view| {
                        view.child(
                            control("cloud-message-dismiss", "Dismiss")
                                .when(blocked, |view| view.opacity(0.35))
                                .when(!blocked, |view| {
                                    view.on_click(cx.listener(move |this, _, _, cx| {
                                        this.dismiss_cloud_message(&dismiss, cx)
                                    }))
                                }),
                        )
                    }),
            );
        }
        // Held for something that does not clear by itself, or a chat the
        // server does not let be read: why and its code (with the reference
        // of a held message), to read out or copy.
        let held = self
            .cloud_held_notice()
            .map(|why| ("cloud-message-held", "Your message is waiting", why));
        let refused = self
            .cloud_read_refused()
            .map(|why| ("cloud-read-refused", "This chat can't be read", why));
        for (id, title, why) in held.into_iter().chain(refused) {
            let said = why.clone();
            view = view.child(
                row()
                    .id(id)
                    .role(Role::Status)
                    .min_h(px(38.))
                    .px_3()
                    .gap_2()
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .child(label(title))
                            .child(label(why).text_size(px(11.))),
                    )
                    .child(
                        control(SharedString::from(format!("{id}-copy")), "Copy").on_click(
                            move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(said.clone()))
                            },
                        ),
                    ),
            );
        }

        if self.has_cloud_creation_notice() {
            view = view.child(self.cloud_notices(cx));
        }
        let preparation = self.cloud_preparation_progress();
        if self.cloud.guest && (self.cloud.guest_status["state"] != "ready" || preparation.visible)
        {
            let inactive = matches!(
                self.cloud.guest_status["state"].as_str(),
                Some("paused" | "pausing" | "archived" | "archiving" | "deleting" | "deleted")
            );
            let issue = if inactive {
                None
            } else {
                crate::cloud::preparation::issue(
                    self.cloud.guest_status["statusCode"]
                        .as_str()
                        .unwrap_or_default(),
                )
                .or_else(|| {
                    ["repository", "environment", "credentials", "agent"]
                        .into_iter()
                        .find_map(|key| {
                            let stage = &self.cloud.guest_status["preparation"][key];
                            (stage["state"] == "failed")
                                .then(|| {
                                    crate::cloud::preparation::issue(
                                        stage["errorCode"].as_str().unwrap_or_default(),
                                    )
                                    .or_else(|| match key {
                                        "repository" => crate::cloud::preparation::issue(
                                            "repository_preparation_failed",
                                        ),
                                        "environment" => crate::cloud::preparation::issue(
                                            "environment_setup_failed",
                                        ),
                                        _ => None,
                                    })
                                })
                                .flatten()
                        })
                })
            };
            let state = self.cloud.guest_status["state"]
                .as_str()
                .unwrap_or("connecting");
            let retry = issue.is_none() && matches!(state, "blocked" | "failed" | "paused");
            let title = if let Some(issue) = issue {
                issue.title
            } else if state == "paused" {
                "Computer sleeping"
            } else if state == "pausing" {
                "Putting computer to sleep"
            } else if matches!(state, "deleting" | "deleted") {
                "Computer deleted or being removed"
            } else if matches!(state, "archiving" | "archived") {
                "Computer archived or being archived"
            } else if retry {
                "Cloud connection needs attention"
            } else {
                preparation.title.as_str()
            };
            // This person's GitHub isn't linked: one line with the GitHub
            // mark, a bold title and a filled Link GitHub.
            let link_github = issue.is_some_and(|issue| {
                issue.recovery == crate::cloud::preparation::Recovery::GithubLink
            });
            view = view.child(
                row()
                    .min_h(px(32.))
                    .px_3()
                    .gap_2()
                    .id("cloud-preparation-status")
                    .role(Role::Status)
                    .aria_label(title.to_owned())
                    .when(link_github, |v| v.min_h(px(40.)))
                    .child(if preparation.busy {
                        crate::acp_catalog::spinner("cloud-preparation-spinner", 14.)
                    } else if link_github {
                        icon("site-github")
                            .size(px(14.))
                            .text_color(rgb(TEXT))
                            .into_any_element()
                    } else {
                        icon("cloud").size(px(14.)).into_any_element()
                    })
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .child(label(title.to_owned()).when(link_github, |v| {
                                v.text_color(rgb(TEXT)).font_weight(FontWeight::MEDIUM)
                            }))
                            .when_some(
                                issue.map(|issue| issue.detail.to_owned()).or_else(|| {
                                    self.cloud.guest_status["message"]
                                        .as_str()
                                        .map(str::to_owned)
                                        .or_else(|| {
                                            preparation.busy.then(|| preparation.next.to_owned())
                                        })
                                }),
                                |view, detail| {
                                    view.child(
                                        label(detail)
                                            .text_size(px(11.))
                                            .when(link_github, |v| v.truncate()),
                                    )
                                },
                            ),
                    )
                    .child(
                        control(
                            "cloud-preparation-details",
                            if self.cloud.preparation_open {
                                "Hide activity"
                            } else {
                                "Activity"
                            },
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.cloud.preparation_open = !this.cloud.preparation_open;
                            if this.cloud.preparation_open {
                                let _ = this
                                    .requests
                                    .unbounded_send(json!({"ui":"cloudPreparationLogs"}));
                            }
                            cx.notify();
                        })),
                    )
                    .when_some(
                        issue.and_then(|issue| issue.recovery.label()),
                        |view, action| {
                            let button = if link_github {
                                crate::cloud_settings::kit::primary_button(
                                    "cloud-preparation-recovery",
                                    action,
                                    true,
                                )
                            } else {
                                control("cloud-preparation-recovery", action)
                            };
                            view.child(button.on_click(cx.listener(move |this, _, _, _| {
                                let ui = match issue.map(|issue| issue.recovery) {
                                    Some(crate::cloud::preparation::Recovery::Agent) => {
                                        "cloudAgentSetup"
                                    }
                                    // Settings → GitHub & repositories, where Connect GitHub links it.
                                    Some(crate::cloud::preparation::Recovery::GithubLink) => {
                                        "cloudGithubLink"
                                    }
                                    _ => "cloudSetup",
                                };
                                let _ = this.requests.unbounded_send(json!({"ui":ui}));
                            })))
                        },
                    )
                    .when(retry && !self.cloud_read_only(), |view| {
                        view.child(
                            control(
                                "retry-cloud-connection",
                                if state == "paused" {
                                    crate::localization::text("chat-queue_tray_resume", cx)
                                } else {
                                    crate::localization::text("chat-attempts_retry", cx)
                                },
                            )
                            .on_click(cx.listener(|this, _, _, _| {
                                let _ = this.requests.unbounded_send(json!({"ui":"resumeCloud"}));
                            })),
                        )
                    }),
            );
            if preparation.busy
                && self.cloud.guest_status["state"] != "ready"
                && !self.cloud.preparation_open
            {
                let completed = preparation
                    .steps
                    .iter()
                    .filter(|step| step.state == crate::cloud::preparation::StepState::Completed)
                    .count();
                let remaining = preparation
                    .steps
                    .iter()
                    .filter(|step| step.state != crate::cloud::preparation::StepState::Completed)
                    .map(|step| format!("{}: {}", step.title, step.state.label()))
                    .collect::<Vec<_>>()
                    .join(" · ");
                view = view.child(
                    div()
                        .id("cloud-preparation-steps")
                        .px_3()
                        .pb_2()
                        .text_size(px(11.))
                        .text_color(rgb(MUTED))
                        .child(if completed == 0 {
                            remaining
                        } else if remaining.is_empty() {
                            format!("{completed} steps done")
                        } else {
                            format!("{completed} done · {remaining}")
                        }),
                );
            }
            if self.cloud.preparation_open {
                let status = &self.cloud.guest_status;
                let mut activity = column()
                    .px_3()
                    .py_2()
                    .gap_1()
                    .border_b_1()
                    .border_color(rgb(BORDER));
                let mut failed_stage = false;
                for step in preparation
                    .steps
                    .iter()
                    .filter(|step| show_preparation_step(status, step))
                {
                    failed_stage |= step.state == crate::cloud::preparation::StepState::Failed;
                    activity = activity.child(
                        row()
                            .gap_2()
                            .child(label(step.title).text_size(px(11.)))
                            .child(label(step.state.label()).text_size(px(11.)).text_color(rgb(
                                if step.state == crate::cloud::preparation::StepState::Failed {
                                    0xeb8f8f
                                } else {
                                    MUTED
                                },
                            ))),
                    );
                    if let Some(error) = status["preparation"][step.key]["errorCode"].as_str() {
                        if let Some(step_issue) = crate::cloud::preparation::issue(error)
                            && issue.is_none_or(|issue| issue.detail != step_issue.detail)
                        {
                            activity = activity.child(
                                label(step_issue.detail)
                                    .text_size(px(11.))
                                    .text_color(rgb(0xeb8f8f)),
                            );
                        }
                    }
                }
                if failed_stage && issue.is_none() {
                    activity =
                        activity.child(control("cloud-prepare-settings", "Review setup").on_click(
                            cx.listener(|this, _, _, _| {
                                let _ = this.requests.unbounded_send(json!({"ui":"cloudSetup"}));
                            }),
                        ));
                }
                let log = &status["preparationLog"];
                activity = activity.child(
                    control("refresh-cloud-preparation-output", "Refresh output").on_click(
                        cx.listener(|this, _, _, _| {
                            let _ = this
                                .requests
                                .unbounded_send(json!({"ui":"cloudPreparationLogs"}));
                        }),
                    ),
                );
                if log.is_object() {
                    let output = format!(
                        "{}{}{}",
                        log["stdout"].as_str().unwrap_or_default(),
                        if log["stdout"].as_str().is_some_and(|s| !s.is_empty()) {
                            "\n"
                        } else {
                            ""
                        },
                        log["stderr"].as_str().unwrap_or_default()
                    );
                    activity = activity
                        .child(label("Initialization output").text_size(px(11.)))
                        .child(
                            column()
                                .id("cloud-preparation-output")
                                .max_h(px(180.))
                                .overflow_y_scroll()
                                .child(
                                    div()
                                        .font_family("Geist Mono")
                                        .text_size(px(11.))
                                        .child(output),
                                ),
                        );
                    if log["truncated"] == true {
                        activity = activity.child(
                            label("Output truncated.")
                                .text_size(px(11.))
                                .text_color(rgb(MUTED)),
                        );
                    }
                }
                if let Some(error) = status["preparationLogError"].as_str() {
                    activity = activity.child(
                        label(error.to_owned())
                            .text_size(px(11.))
                            .text_color(rgb(0xeb8f8f)),
                    );
                }
                view = view.child(activity);
            }
        }

        if let Some(notice) = &self.transcript_state.notice {
            view = view.child(
                row()
                    .id("transcript-refresh-notice")
                    .role(Role::Status)
                    .min_h(px(32.))
                    .px_3()
                    .py_1()
                    .gap_2()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(icon("refresh").size(px(14.)).text_color(rgb(MUTED)))
                    .child(label(notice.clone()).flex_1().min_w_0().text_size(px(11.)))
                    .child(
                        control("retry-transcript", tr(cx, msg::chat::attempts_retry))
                            .tab_index(0)
                            .h(px(24.))
                            .on_click(cx.listener(|this, _, _, cx| this.retry_transcript(cx))),
                    ),
            );
        }

        if self.provider_update_notice() {
            view = view.child(
                row()
                    .id("provider-updates-notice")
                    .role(Role::Status)
                    .min_h(px(32.))
                    .px_3()
                    .py_1()
                    .gap_2()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(icon("refresh").size(px(14.)).text_color(rgb(MUTED)))
                    .child(
                        label(tr(cx, msg::native::agent_provider_updates))
                            .flex_1()
                            .min_w_0()
                            .text_size(px(11.)),
                    )
                    .child(
                        control("review-provider-updates", tr(cx, msg::native::review))
                            .h(px(24.))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.settings = true;
                                this.select_settings_section(
                                    crate::settings_view::Section::Providers,
                                    cx,
                                );
                                window.focus(&this.settings_nav_focus, cx);
                            })),
                    ),
            );
        }
        if !self.connected && !self.cloud.guest && !self.cloud.mode {
            view = view.child(
                row()
                    .id("connection-alert")
                    .role(Role::Status)
                    .min_h(px(32.))
                    .px_3()
                    .py_1()
                    .gap_2()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(icon("globe").size(px(14.)).text_color(rgb(0xe2b876)))
                    .child(
                        label(self.status.clone())
                            .flex_1()
                            .min_w_0()
                            .text_size(px(11.)),
                    ),
            );
        }
        if let Some((id, message, local)) = alert {
            let lower = message.to_lowercase();
            let title = if lower.contains("auth")
                || lower.contains("sign in")
                || lower.contains("api key")
                || lower.contains("log in")
            {
                "Sign in to continue"
            } else if lower.contains("quota")
                || lower.contains("rate limit")
                || lower.contains("usage limit")
            {
                "Usage limit reached"
            } else if lower.contains("not installed") {
                "Agent unavailable"
            } else if lower.contains("file") || lower.contains("save") {
                "File needs attention"
            } else {
                "Something went wrong"
            };
            let expanded = self.expanded_alert.as_deref() == Some(&id);
            let restore = id.clone();
            let account_action = lower.contains("auth")
                || lower.contains("sign in")
                || lower.contains("api key")
                || lower.contains("log in")
                || lower.contains("not installed")
                || lower.contains("quota")
                || lower.contains("usage limit");
            let toggle = id.clone();
            let dismiss = id.clone();
            let copy = message.clone();
            view = view.child(
                column()
                    .id("composer-error")
                    .role(Role::Alert)
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(
                        row()
                            .min_h(px(32.))
                            .px_3()
                            .py_1()
                            .gap_2()
                            .child(
                                icon("danger-triangle")
                                    .size(px(14.))
                                    .text_color(rgb(0xe2b876)),
                            )
                            .child(
                                row()
                                    .id("expand-composer-error")
                                    .cursor_pointer()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(title),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_size(px(11.))
                                            .text_color(rgb(MUTED))
                                            .text_ellipsis()
                                            .child(message.clone()),
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.expanded_alert =
                                            if this.expanded_alert.as_deref() == Some(&toggle) {
                                                None
                                            } else {
                                                Some(toggle.clone())
                                            };
                                        cx.notify();
                                    })),
                            )
                            .child(
                                icon_button("copy-composer-error", "copy", "Copy error details")
                                    .size(px(24.))
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            copy.clone(),
                                        ))
                                    }),
                            )
                            .when(!local, |d| {
                                d.child(
                                    crate::styling::solid_action(
                                        "restore-provider-message",
                                        "Restore message",
                                        true,
                                        true,
                                    )
                                    .h(px(26.))
                                    .text_size(px(11.))
                                    .on_click(cx.listener(
                                        move |this, _, window, cx| {
                                            this.restore_provider_message(
                                                restore.clone(),
                                                window,
                                                cx,
                                            )
                                        },
                                    )),
                                )
                            })
                            .when(account_action, |d| {
                                d.child(
                                    control(
                                        "composer-error-settings",
                                        tr(cx, msg::common::settings),
                                    )
                                    .h(px(26.))
                                    .text_size(px(11.))
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.settings = true;
                                            cx.notify();
                                        },
                                    )),
                                )
                            })
                            .child(
                                icon_button(
                                    "dismiss-error",
                                    "close",
                                    crate::localization::text("chat-message_row_dismiss_error", cx),
                                )
                                .size(px(24.))
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        if local {
                                            this.error = None;
                                        } else {
                                            this.dismissed_alerts.insert(dismiss.clone());
                                        }
                                        this.expanded_alert = None;
                                        cx.notify();
                                    },
                                )),
                            ),
                    )
                    .when(expanded, |d| {
                        d.child(
                            div()
                                .id("composer-error-details")
                                .max_h(px(160.))
                                .overflow_y_scroll()
                                .px_3()
                                .py_2()
                                .border_t_1()
                                .border_color(rgb(BORDER))
                                .text_size(px(11.))
                                .line_height(px(18.))
                                .text_color(rgb(MUTED))
                                .child(message),
                        )
                    }),
            );
        }
        if self.connection_notice.is_some() || !self.uncertain_drafts.is_empty() {
            view = view.child(self.connection_recovery_view(cx));
        }
        if self.is_working() {
            view = view.child(
                row()
                    .id("agent-working-tray")
                    .role(Role::Status)
                    .min_h(px(32.))
                    .px_3()
                    .gap_2()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(div().size(px(5.)).rounded_full().bg(rgb(0x89ca21)))
                    .child(
                        label(tr(cx, msg::projects::masters_working))
                            .text_color(rgb(TEXT))
                            .text_size(px(11.)),
                    )
                    .child(
                        label(tr(cx, msg::native::new_messages_join_the_queue)).text_size(px(10.)),
                    )
                    .child(div().flex_1()),
            );
        }
        view.into_any_element()
    }
    pub(super) fn access_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        column()
            .id("access-menu")
            .role(Role::ListBox)
            .aria_label(tr(cx, msg::chat::chat_composer_agent_access))
            .occlude()
            .absolute()
            .bottom_full()
            .mb_2()
            .left(px(40.))
            .w(px((self.content_width - 80.).clamp(200., 256.)))
            .p_1()
            .gap(px(0.))
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(0x343434))
            .bg(rgb(0x20211e))
            .shadow_lg()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                label(tr(cx, msg::native::agent_access))
                    .text_size(px(10.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(MUTED))
                    .px_2()
                    .pt(px(6.))
                    .pb(px(4.)),
            )
            .children(
                zuse_protocol::presentation::ACCESS_LEVELS
                    .into_iter()
                    .enumerate()
                    .map(|(i, mode)| {
                        let details = zuse_protocol::presentation::access_details(mode);
                        row()
                            .id(("access-mode", i))
                            .role(Role::ListBoxOption)
                            .aria_label(details.label)
                            .aria_selected(self.sandbox == mode)
                            .cursor_pointer()
                            .px_2()
                            .py_2()
                            .gap_2()
                            .rounded(px(6.))
                            .when(self.access_active == i, |view| view.bg(rgb(0x2b2b28)))
                            .hover(|d| d.bg(rgb(0x2b2b28)))
                            .child(
                                column()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(4.))
                                    .child(
                                        row()
                                            .gap_2()
                                            .child(
                                                svg()
                                                    .path(details.icon)
                                                    .size(px(14.))
                                                    .flex_none()
                                                    .text_color(rgb(TEXT)),
                                            )
                                            .child(
                                                div()
                                                    .text_color(rgb(TEXT))
                                                    .text_size(px(12.))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .child(details.label),
                                            ),
                                    )
                                    .child(
                                        label(details.description)
                                            .text_size(px(11.))
                                            .line_height(px(16.)),
                                    ),
                            )
                            .when(self.sandbox == mode, |view| {
                                view.child(icon("check").size(px(14.)).text_color(rgb(TEXT)))
                            })
                            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                                if this.access_active != i {
                                    this.access_active = i;
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.choose_access(mode, cx);
                                window.focus(&this.input.focus_handle(cx), cx);
                                cx.notify();
                            }))
                    }),
            )
            .child(
                label(if self.access_save.is_some() {
                    "Saving permission mode…"
                } else if self.selected.is_none() {
                    "Used when you start this chat."
                } else {
                    "Saved for this chat and its next turns."
                })
                .px_2()
                .py_2()
                .text_size(px(10.))
                .text_color(rgb(FAINT)),
            )
            .into_any_element()
    }
    pub(super) fn composer_add_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        column()
            .id("composer-add-menu")
            .absolute()
            .bottom_full()
            .mb_2()
            .left_0()
            .w(px(220.))
            .p_1()
            .rounded_lg()
            .border_1()
            .border_color(rgb(0x343434))
            .bg(rgb(0x20211e))
            .shadow_lg()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                control(
                    "attach-files-menu",
                    tr(cx, msg::native::attach_images_or_files),
                )
                .h(px(34.))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.add_menu = false;
                    this.pick_attachments(cx);
                    cx.notify();
                })),
            )
            .child(
                control(
                    "composer-tools-settings",
                    tr(cx, msg::native::plugins_connections),
                )
                .h(px(34.))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.add_menu = false;
                    this.settings = true;
                    this.plugin_action(json!({"action":"list"}));
                    cx.notify();
                })),
            )
            .into_any_element()
    }
}
