use super::*;

impl RepositoryPanel {
    pub(super) fn variables_overlay(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let overlay = self.secrets.overlay.clone()?;
        let busy = self
            .pending
            .values()
            .any(|pending| pending.kind.starts_with("secret-"));
        let viewport = window.viewport_size();
        let error = self.secrets.error.clone();
        let footer = |left: Option<AnyElement>,
                      label: String,
                      danger: bool,
                      enabled: bool,
                      cx: &mut Context<Self>| {
            row()
                .items_center()
                .gap(px(10.))
                .px(px(18.))
                .py(px(12.))
                .border_t_1()
                .border_color(palette::rgb(BORDER))
                .bg(s::frame_bg().opacity(0.5))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .when_some(left, |v, left| v.child(left)),
                )
                .child(
                    cs::button("variables-cancel", "Cancel", false, false, false)
                        .on_click(cx.listener(|this, _, _, cx| this.close_variables(cx))),
                )
                .child(
                    cs::button("variables-confirm", label, !danger, !enabled || busy, busy)
                        .when(danger, |v| {
                            v.bg(hsla(0., 0.72, 0.52, 1.)).text_color(white())
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if enabled {
                                this.submit_variables(cx)
                            }
                        })),
                )
        };
        let title = |text: String, detail: &'static str, cx: &mut Context<Self>| {
            row()
                .items_start()
                .gap(px(12.))
                .px(px(18.))
                .pt(px(16.))
                .pb(px(12.))
                .child(
                    column()
                        .flex_1()
                        .min_w_0()
                        .gap(px(4.))
                        .child(
                            div()
                                .text_size(px(16.))
                                .line_height(px(22.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette::rgb(TEXT))
                                .child(text),
                        )
                        .when(!detail.is_empty(), |v| v.child(s::description_text(detail))),
                )
                .child(
                    cs::icon_button("variables-close", "close", "Close", false, false)
                        .on_click(cx.listener(|this, _, _, cx| this.close_variables(cx))),
                )
        };
        let (panel, sheet) = match overlay {
            Overlay::Add { one_by_one, secret } => {
                let parsed = self.pending_variables(cx);
                let mut body = column().flex_1().min_h_0().gap(px(10.)).px(px(18.));
                if one_by_one {
                    body = body
                        .child(form::line_field(self.secrets.name.clone()).flex_none())
                        .child(
                            form::line_field(if secret {
                                self.secrets.value.clone()
                            } else {
                                self.secrets.plain.clone()
                            })
                            .flex_none(),
                        );
                } else {
                    body = body.child(
                        div()
                            .w_full()
                            .min_h(px(220.))
                            .px(px(12.))
                            .py(px(10.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(palette::tone(
                                hsla(83. / 360., 0.72, 0.46, 0.7),
                                hsla(83. / 360., 0.74, 0.43, 0.7),
                            ))
                            .bg(palette::tone(
                                hsla(0., 0., 0.06, 1.),
                                hsla(0., 0., 0.98, 1.),
                            ))
                            .child(self.secrets.paste.clone()),
                    );
                    if !parsed.rows.is_empty() || !parsed.skipped.is_empty() {
                        let mut list = column()
                            .id("variables-preview")
                            .max_h(px(260.))
                            .overflow_y_scroll()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(palette::rgb(BORDER));
                        for (i, (name, value)) in parsed.rows.iter().enumerate() {
                            let shown = (!secret).then_some(value.as_str());
                            let replaces = if secret {
                                self.existing_secret_revision(name) > 0
                            } else {
                                self.environment
                                    .variables()
                                    .is_some_and(|v| v.contains_key(name))
                            };
                            list = list.child(
                                row()
                                    .gap(px(12.))
                                    .items_center()
                                    .px(px(12.))
                                    .py(px(7.))
                                    .when(i > 0, |v| {
                                        v.border_t_1().border_color(palette::rgb(BORDER))
                                    })
                                    .child(
                                        div()
                                            .w(px(200.))
                                            .flex_none()
                                            .font_family("Geist Mono")
                                            .text_size(px(12.))
                                            .text_color(palette::rgb(TEXT))
                                            .truncate()
                                            .child(name.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .child(form::mono(value_text(shown))),
                                    )
                                    .when(replaces, |v| {
                                        v.child(cs::badge("Replaces", true, false))
                                    }),
                            );
                        }
                        body = body
                            .child(
                                row()
                                    .gap(px(10.))
                                    .child(s::title_text(format!(
                                        "{} variable{}",
                                        parsed.rows.len(),
                                        if parsed.rows.len() == 1 { "" } else { "s" }
                                    )))
                                    .when(!parsed.skipped.is_empty(), |v| {
                                        v.child(form::message(
                                            &format!(
                                                "Skipping line{} {} (not NAME=value)",
                                                if parsed.skipped.len() == 1 { "" } else { "s" },
                                                parsed
                                                    .skipped
                                                    .iter()
                                                    .map(|n| n.to_string())
                                                    .collect::<Vec<_>>()
                                                    .join(", ")
                                            ),
                                            true,
                                        ))
                                    }),
                            )
                            .child(list);
                    }
                }
                body = body.child(
                    row().gap(px(14.)).child(
                        cs::icon_label_button(
                            "variables-mode",
                            if one_by_one { "upload" } else { "plus" },
                            if one_by_one {
                                "Paste a .env instead"
                            } else {
                                "Add one by one"
                            },
                            false,
                            false,
                            false,
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.open_variables(
                                    Overlay::Add {
                                        one_by_one: !one_by_one,
                                        secret,
                                    },
                                    window,
                                    cx,
                                )
                            },
                        )),
                    ),
                );
                if let Some(error) = &error {
                    body = body.child(form::message(error, true));
                }
                let count = parsed.rows.len();
                let toggle =
                    row()
                        .gap(px(10.))
                        .items_center()
                        .child(s::toggle("variables-secret", secret, "Secret").on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.secrets.overlay = Some(Overlay::Add {
                                    one_by_one,
                                    secret: !secret,
                                });
                                cx.notify();
                            }),
                        ))
                        .child(s::title_text("Secret"))
                        .child(s::description_text(if secret {
                            "Encrypted; can't be read back"
                        } else {
                            "Plain text, saved with setup"
                        }))
                        .into_any_element();
                let label = if count > 1 {
                    format!("Save {count} variables")
                } else {
                    "Save".into()
                };
                (
                    column()
                        .size_full()
                        .child(title(
                            if self.secrets.personal { "Add secrets" } else { "Add variables" }.into(),
                            if one_by_one && self.secrets.personal {
                                "Enter one name and value."
                            } else if one_by_one {
                                "One name and value. Turn Secret off for non-sensitive settings."
                            } else {
                                "Paste a .env file. Every line becomes a row you can review before saving."
                            },
                            cx,
                        ))
                        .child(body)
                        .child(div().flex_1())
                        .child(footer(
                            (!self.secrets.personal).then_some(toggle),
                            label,
                            false,
                            count > 0,
                            cx,
                        )),
                    true,
                )
            }
            Overlay::EditSecret {
                name,
                replace,
                id,
                revision,
            } => {
                let used = self.environment.secret_selected(&id);
                let managed = self.environment.repository_managed();
                let mut body = column().gap(px(12.)).px(px(18.)).pb(px(16.));
                body = body.child(
                    column()
                        .gap(px(6.))
                        .child(s::description_text("Name"))
                        .child(
                            value_pill(SensitiveText::new(name.clone()), true)
                                .w_full()
                                .justify_start(),
                        ),
                );
                let edit = Overlay::EditSecret {
                    id: id.clone(),
                    name: name.clone(),
                    revision,
                    replace: true,
                };
                body = body.child(
                    column()
                        .gap(px(6.))
                        .child(s::description_text("Value"))
                        .child(if replace {
                            form::line_field(self.secrets.value.clone()).into_any_element()
                        } else {
                            row()
                                .h(px(32.))
                                .px(px(12.))
                                .rounded(px(7.))
                                .bg(s::frame_bg())
                                .items_center()
                                .justify_between()
                                .child(form::mono(value_text(None)))
                                .child(
                                    cs::button(
                                        "replace-secret-value",
                                        "Replace value",
                                        false,
                                        false,
                                        false,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, window, cx| {
                                            this.secrets.overlay = Some(edit.clone());
                                            window.focus(&this.secrets.value.focus_handle(cx), cx);
                                            cx.notify();
                                        },
                                    )),
                                )
                                .into_any_element()
                        }),
                );
                let bind = id.clone();
                if !self.secrets.personal {
                    body = body.child(
                    row()
                        .items_center()
                        .gap(px(12.))
                        .p(px(12.))
                        .rounded(px(8.))
                        .bg(s::frame_bg().opacity(0.5))
                        .child(
                            column()
                                .flex_1()
                                .gap(px(2.))
                                .child(s::title_text("Available to setup commands"))
                                .child(s::description_text(
                                    "The agent and services always get it. Setup commands only when this is on.",
                                )),
                        )
                        .child(
                            s::toggle("secret-in-setup", used, "Available to setup commands")
                                .when(managed, |v| v.opacity(0.5))
                                .when(!managed, |v| {
                                    v.on_click(cx.listener(move |this, _, _, cx| {
                                        this.environment.select_secret(bind.clone(), !used);
                                        cx.notify();
                                    }))
                                }),
                        ),
                    );
                }
                if let Some(error) = &error {
                    body = body.child(form::message(error, true));
                }
                (
                    column()
                        .child(title("Edit secret".into(), "", cx))
                        .child(body)
                        .child(footer(None, "Save changes".into(), false, true, cx)),
                    false,
                )
            }
            Overlay::EditVariable { name } => (
                column()
                    .child(title("Edit variable".into(), "", cx))
                    .child(
                        column()
                            .gap(px(12.))
                            .px(px(18.))
                            .pb(px(16.))
                            .child(
                                column()
                                    .gap(px(6.))
                                    .child(s::description_text("Name"))
                                    .child(
                                        value_pill(SensitiveText::new(name.clone()), true)
                                            .w_full()
                                            .justify_start(),
                                    ),
                            )
                            .child(
                                column()
                                    .gap(px(6.))
                                    .child(s::description_text("Value"))
                                    .child(form::line_field(self.secrets.plain.clone())),
                            ),
                    )
                    .child(footer(None, "Save changes".into(), false, true, cx)),
                false,
            ),
            Overlay::DeleteSecret { name, .. } | Overlay::DeleteVariable { name } => (
                column()
                    .child(title(
                        format!("Delete {name}?"),
                        "Running computers keep their current environment.",
                        cx,
                    ))
                    .child(footer(None, "Delete".into(), true, true, cx)),
                false,
            ),
        };
        let card = div()
            .id("variables-dialog")
            .role(Role::Dialog)
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .bg(palette::tone(hsla(132. / 360., 0.05, 0.105, 1.), white()))
            .border_1()
            .border_color(s::card_border())
            .rounded(px(12.))
            .overflow_hidden()
            .shadow_lg()
            .child(panel);
        let card = if sheet {
            card.w(px(560_f32.min(f32::from(viewport.width) - 32.)))
                .h(viewport.height - px(24.))
        } else {
            card.w(px(460_f32.min(f32::from(viewport.width) - 32.)))
        };
        let backdrop = div()
            .w(viewport.width)
            .h(viewport.height)
            .occlude()
            .bg(rgba(0x00000099))
            .flex()
            .p(px(12.))
            .when(sheet, |v| v.justify_end())
            .when(!sheet, |v| v.items_center().justify_center())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_variables(cx)),
            )
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.close_variables(cx);
                    cx.stop_propagation();
                }
            }))
            .child(card);
        Some(
            deferred(
                anchored()
                    .anchor(Anchor::TopLeft)
                    .position(point(px(0.), px(0.)))
                    .child(backdrop),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }
}
