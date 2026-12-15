use super::*;

impl RepositoryPanel {
    pub(super) fn routing_editor(&self, scope: &str, busy: bool, cx: &mut Context<Self>) -> Div {
        let protocols = segmented(
            "cloud-routing-protocol",
            &[
                (None, "Provider default"),
                (Some("messages"), "Messages"),
                (Some("responses"), "Responses"),
                (Some("chat-completions"), "Chat completions"),
            ],
            self.connections.protocol,
            !busy,
            cx,
            |this, value, _| this.connections.protocol = value,
        );
        let field = |label: &'static str, tip: &'static str, input: &Entity<TextInput>| {
            column()
                .gap(px(6.))
                .child(kit::title_with_tip(label, tip))
                .child(form::line_field(input.clone()))
        };
        column()
            .gap(px(12.))
            .px(px(kit::INSET))
            .pb(px(kit::INSET))
            .pt(px(4.))
            .child(field(
                "Models",
                "Model IDs this connection serves, comma separated. Leave blank to serve every model the key can run.",
                &self.connections.models,
            ))
            .child(field(
                "Gateway",
                "Optional. The gateway receives this connection's own key, so use a dedicated one. HTTPS on port 443; private addresses and redirects are blocked.",
                &self.connections.endpoint,
            ))
            .child(
                row()
                    .items_center()
                    .gap(px(10.))
                    .child(div().flex_1().child(kit::title_with_tip(
                        "Protocol",
                        "What the gateway speaks. Provider default sends requests straight to the provider.",
                    )))
                    .child(protocols),
            )
            .when_some(self.connections.error.clone(), |v, error| {
                v.child(form::message(&error, true))
            })
            .child(
                row()
                    .justify_end()
                    .gap(px(6.))
                    .child(
                        kit::quiet_button(SharedString::from(format!("cloud-routing-cancel-{scope}")), "Cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.connections.selected = None;
                                this.connections.error = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        kit::primary_button(
                            SharedString::from(format!("cloud-routing-save-{scope}")),
                            if busy { "Saving…" } else { "Save" },
                            !busy,
                        )
                        .when(!busy, |b| {
                            b.on_click(cx.listener(|this, _, _, cx| this.save_routing(cx)))
                        }),
                    ),
            )
    }
}

impl RepositoryPanel {
    pub(in crate::cloud_repositories) fn policy_section(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let policy = self.connections.policy.as_ref()?;
        let admin = self.connections.admin();
        let mut body = column();
        let personal_title = kit::title_with_tip(
            "Members can use their own API keys",
            "When off, every chat runs on workspace connections. Subscriptions stay personal.",
        );
        if admin {
            body = body
                .child(
                    s::row(true)
                        .flex_nowrap()
                        .child(div().flex_1().min_w_0().child(personal_title))
                        .child(
                            s::toggle(
                                "cloud-policy-personal-keys",
                                self.connections.allow_personal,
                                "Members can use their own API keys",
                            )
                            .tab_index(0)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.connections.allow_personal = !this.connections.allow_personal;
                                cx.notify();
                            })),
                        ),
                )
                .child(self.allowed_models_row(cx));
        } else {
            let allowed = strings(&policy["allowedModels"]);
            body = body
                .child(
                    s::row(true)
                        .flex_nowrap()
                        .child(div().flex_1().min_w_0().child(personal_title))
                        .child(if self.connections.saved_allow_personal() {
                            kit::pill("On", Tone::Ready)
                        } else {
                            kit::pill("Off", Tone::Neutral)
                        }),
                )
                .child(kit::row_item(
                    false,
                    None,
                    "Allowed models",
                    if allowed.is_empty() {
                        "Every model".to_owned()
                    } else {
                        allowed
                            .iter()
                            .map(|id| model_label(&self.connections.catalog, id))
                            .collect::<Vec<_>>()
                            .join(", ")
                    },
                    None,
                ));
        }
        let busy = self.connections_busy();
        let bar = (admin && self.policy_dirty(cx)).then(|| {
            let reset = kit::reset_button("cloud-policy-reset", !busy).when(!busy, |b| {
                b.on_click(cx.listener(|this, _, _, cx| this.reset_policy(cx)))
            });
            let save = kit::primary_button(
                "cloud-policy-save",
                if busy { "Saving…" } else { "Save" },
                !busy,
            )
            .when(!busy, |b| {
                b.on_click(cx.listener(|this, _, _, cx| this.save_policy(cx)))
            });
            kit::unsaved_bar(self.viewport, reset, save).into_any_element()
        });
        Some(
            kit::section(
                "Workspace policy",
                if admin {
                    "Rules for every chat in this workspace."
                } else {
                    "Rules for every chat in this workspace, set by owners and admins."
                },
                None,
                body,
            )
            .when_some(bar, |v, bar| v.child(bar)),
        )
    }
}

const MODEL_MENU_WIDTH: f32 = 300.;

impl RepositoryPanel {
    /// Adds or removes one model from the draft; the picker stays open.
    pub(super) fn toggle_allowed_model(&mut self, id: &str, cx: &mut Context<Self>) {
        let allowed = &mut self.connections.allowed;
        if let Some(at) = allowed.iter().position(|m| m == id) {
            allowed.remove(at);
        } else {
            allowed.push(id.to_owned());
        }
        cx.notify();
    }
    fn allow_every_model(&mut self, cx: &mut Context<Self>) {
        self.connections.allowed.clear();
        self.connections.model_menu = false;
        cx.notify();
    }
    fn set_model_menu(&mut self, open: bool, cx: &mut Context<Self>) {
        self.connections.model_menu = open;
        self.connections.model_search.update(cx, |input, cx| {
            input.set_value(String::new(), cx);
            if open {
                input.focus(cx);
            }
        });
        cx.notify();
    }

    /// "Allowed models": a picker of the models cloud chats can run, with
    /// the chosen ones as removable chips. Nothing chosen allows every model.
    fn allowed_models_row(&self, cx: &mut Context<Self>) -> Div {
        let connections = &self.connections;
        let open = connections.model_menu;
        let trigger = kit::select_trigger(
            "cloud-policy-models",
            allowed_summary(&connections.catalog, &connections.allowed),
            open,
        )
        .w(px(220.))
        .on_click(cx.listener(move |this, _, _, cx| this.set_model_menu(!open, cx)));
        let mut picker = div().relative().flex_none().child(trigger);
        if open {
            picker = picker.child(
                // Anchored at the trigger's middle with half its height
                // (plus a gap) of clear space on both sides, so the menu
                // clears the trigger whether it opens down or, near the
                // window's bottom, up.
                div()
                    .absolute()
                    .right(px(0.))
                    .top(relative(0.5))
                    .child(deferred(
                        anchored().anchor(Anchor::TopRight).child(
                            div()
                                .py(px(s::CONTROL_HEIGHT / 2. + 4.))
                                .child(self.model_menu(cx)),
                        ),
                    )),
            );
        }
        let chips = (!connections.allowed.is_empty()).then(|| {
            let mut chips = row().flex_wrap().gap(px(6.));
            for id in &connections.allowed {
                let label = model_label(&connections.catalog, id).to_owned();
                let provider = connections
                    .catalog
                    .iter()
                    .find(|g| g.models.iter().any(|(m, _)| m == id))
                    .map(|g| g.provider.clone());
                let remove = id.clone();
                chips = chips.child(
                    row()
                        .flex_none()
                        .h(px(24.))
                        .pl(px(8.))
                        .pr(px(2.))
                        .gap(px(6.))
                        .items_center()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(palette::rgb(BORDER))
                        .bg(s::frame_bg().opacity(0.6))
                        .text_size(px(12.))
                        .text_color(palette::rgb(TEXT))
                        .when_some(provider, |chip, provider| {
                            chip.child(
                                icon(crate::shell::provider_icon(&provider))
                                    .size(px(12.))
                                    .text_color(palette::rgb(MUTED)),
                            )
                        })
                        .child(label.clone())
                        .child(
                            div()
                                .id(SharedString::from(format!(
                                    "cloud-policy-model-remove-{id}"
                                )))
                                .role(Role::Button)
                                .aria_label(SharedString::from(format!("Remove {label}")))
                                .size(px(18.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(4.))
                                .cursor_pointer()
                                .text_color(palette::rgb(MUTED))
                                .hover(|v| v.bg(s::frame_bg()).text_color(palette::rgb(TEXT)))
                                .child(icon("close").size(px(11.)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_allowed_model(&remove, cx)
                                })),
                        ),
                );
            }
            chips
        });
        s::row(false)
            .flex_col()
            .items_stretch()
            .gap(px(8.))
            .child(
                row()
                    .items_center()
                    .gap(px(12.))
                    .child(div().flex_1().min_w_0().child(kit::title_with_tip(
                        "Allowed models",
                        "Applies to every connection, subscriptions included. Every model stays allowed until you pick some.",
                    )))
                    .child(picker),
            )
            .when_some(chips, |v, chips| v.child(chips))
    }

    /// The open picker: search, "Every model", then each provider's models
    /// with a check on the allowed ones.
    fn model_menu(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let connections = &self.connections;
        let query = connections
            .model_search
            .read(cx)
            .value(cx)
            .trim()
            .to_lowercase();
        let matches = |id: &str, label: &str| {
            query.is_empty()
                || id.to_lowercase().contains(&query)
                || label.to_lowercase().contains(&query)
        };
        let mut list = column().gap(px(1.));
        if query.is_empty() {
            list = list
                .child(
                    kit::select_option(
                        "cloud-policy-model-every",
                        "Every model",
                        "No limit. New models are allowed as they arrive.",
                        connections.allowed.is_empty(),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.allow_every_model(cx))),
                )
                .child(kit::menu_separator());
        }
        // Saved ids the catalog no longer lists stay removable.
        let unknown: Vec<(String, String)> = connections
            .allowed
            .iter()
            .filter(|id| {
                !connections
                    .catalog
                    .iter()
                    .any(|g| g.models.iter().any(|(m, _)| m == *id))
            })
            .map(|id| (id.clone(), id.clone()))
            .collect();
        let other = ModelGroup {
            provider: String::new(),
            name: "Other".into(),
            models: unknown,
        };
        let mut shown = 0;
        for group in connections.catalog.iter().chain(std::iter::once(&other)) {
            let models: Vec<_> = group
                .models
                .iter()
                .filter(|(id, label)| matches(id, label))
                .collect();
            if models.is_empty() {
                continue;
            }
            shown += models.len();
            list = list.child(
                row()
                    .px(px(8.))
                    .pt(px(8.))
                    .pb(px(4.))
                    .gap(px(6.))
                    .items_center()
                    .text_size(px(11.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette::rgb(MUTED))
                    .when(!group.provider.is_empty(), |v| {
                        v.child(icon(crate::shell::provider_icon(&group.provider)).size(px(12.)))
                    })
                    .child(group.name.clone()),
            );
            for (id, label) in models {
                let on = connections.allowed.contains(id);
                let toggle = id.clone();
                list = list.child(
                    row()
                        .id(SharedString::from(format!("cloud-policy-model-{id}")))
                        .role(Role::MenuItemCheckBox)
                        .aria_label(SharedString::from(label.clone()))
                        .aria_selected(on)
                        .tab_index(0)
                        .h(px(28.))
                        .px(px(8.))
                        .gap(px(8.))
                        .items_center()
                        .rounded(px(6.))
                        .cursor_pointer()
                        .hover(|v| v.bg(s::frame_bg()))
                        .child(
                            div()
                                .flex_none()
                                .size(px(14.))
                                .rounded(px(4.))
                                .border_1()
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(on, |v| {
                                    v.bg(kit::accent()).border_color(kit::accent()).child(
                                        icon("check").size(px(10.)).text_color(kit::on_accent()),
                                    )
                                })
                                .when(!on, |v| v.border_color(palette::rgb(MUTED).opacity(0.6))),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(palette::rgb(TEXT))
                                .child(label.clone()),
                        )
                        .when(label != id, |v| {
                            v.child(
                                div()
                                    .flex_none()
                                    .max_w(px(120.))
                                    .truncate()
                                    .font_family("Geist Mono")
                                    .text_size(px(10.))
                                    .text_color(palette::rgb(MUTED))
                                    .child(id.clone()),
                            )
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_allowed_model(&toggle, cx)
                        })),
                );
            }
        }
        if shown == 0 {
            list = list.child(div().px(px(8.)).py(px(10.)).child(s::description_text(
                if connections.catalog.is_empty() && query.is_empty() {
                    "Models appear once a coding agent is connected."
                } else {
                    "No models match."
                },
            )));
        }
        kit::menu_surface()
            .id("cloud-policy-models-menu")
            .role(Role::Menu)
            .w(px(MODEL_MENU_WIDTH))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.connections.model_menu = false;
                cx.notify();
            }))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    this.connections.model_menu = false;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(
                div()
                    .p(px(4.))
                    .pb(px(6.))
                    .child(form::line_field(connections.model_search.clone())),
            )
            .child(
                div()
                    .id("cloud-policy-models-list")
                    .max_h(px(280.))
                    .overflow_y_scroll()
                    .child(list),
            )
    }
}
