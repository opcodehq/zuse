use super::*;
use crate::tooltip::TooltipExt as _;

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

const MODEL_MENU_WIDTH: f32 = 280.;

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
        if open && (self.connections.catalog_stale || self.connections.catalog_error.is_some()) {
            self.connections.catalog_error = None;
            self.load_model_catalog(cx);
        }
        self.connections.model_menu = open;
        self.connections.model_search.update(cx, |input, cx| {
            input.set_value(String::new(), cx);
            if open {
                input.focus(cx);
            }
        });
        cx.notify();
    }

    /// "Allowed models": a picker of the models cloud chats can run, its
    /// trigger summing up the choice. Nothing chosen allows every model.
    fn allowed_models_row(&self, cx: &mut Context<Self>) -> Div {
        let connections = &self.connections;
        let open = connections.model_menu;
        let trigger = kit::select_trigger(
            "cloud-policy-models",
            allowed_summary(&connections.catalog, &connections.allowed),
            open,
        )
        .w(px(240.))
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
        s::row(false)
            .flex_nowrap()
            .items_center()
            .child(div().flex_1().min_w_0().child(kit::title_with_tip(
                "Allowed models",
                "Applies to every connection, subscriptions included. Every model stays allowed until you pick some.",
            )))
            .child(picker)
    }

    /// The open picker: search, "Every model", then each provider's models
    /// under its name, a check on the allowed ones.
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
        let check = |on: bool| {
            div()
                .flex_none()
                .size(px(16.))
                .flex()
                .items_center()
                .justify_center()
                .when(on, |v| {
                    v.child(icon("check").size(px(13.)).text_color(kit::accent()))
                })
        };
        let mut list = column().gap(px(1.));
        if query.is_empty() {
            let every = connections.allowed.is_empty();
            list = list
                .child(
                    row()
                        .id("cloud-policy-model-every")
                        .role(Role::MenuItemRadio)
                        .aria_label("Every model")
                        .aria_selected(every)
                        .tab_index(0)
                        .h(px(40.))
                        .px(px(8.))
                        .gap(px(10.))
                        .items_center()
                        .rounded(px(6.))
                        .cursor_pointer()
                        .hover(|v| v.bg(s::frame_bg()))
                        .child(
                            column()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .line_height(px(16.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(palette::rgb(TEXT))
                                        .child("Every model"),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .line_height(px(14.))
                                        .text_color(palette::rgb(MUTED))
                                        .child("Including new ones as they arrive"),
                                ),
                        )
                        .child(check(every))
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
                    .h(px(28.))
                    .px(px(8.))
                    .mt(px(if shown == models.len() { 0. } else { 4. }))
                    .gap(px(8.))
                    .items_center()
                    .text_size(px(11.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette::rgb(MUTED))
                    .when(!group.provider.is_empty(), |v| {
                        v.child(
                            icon(crate::shell::provider_icon(&group.provider))
                                .flex_none()
                                .size(px(13.)),
                        )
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
                        .h(px(32.))
                        .pl(px(29.))
                        .pr(px(8.))
                        .gap(px(10.))
                        .items_center()
                        .rounded(px(6.))
                        .cursor_pointer()
                        .hover(|v| v.bg(s::frame_bg()))
                        .when(label != id, |v| v.tip(id.clone()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(palette::rgb(TEXT))
                                .child(label.clone()),
                        )
                        .child(check(on))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_allowed_model(&toggle, cx)
                        })),
                );
            }
        }
        if let Some(error) = connections.catalog_error.clone() {
            list = list.child(
                row()
                    .px(px(8.))
                    .py(px(10.))
                    .gap(px(8.))
                    .items_center()
                    .child(div().flex_1().min_w_0().child(s::description_text(format!(
                        "Couldn’t load models. {error}"
                    ))))
                    .child(
                        kit::quiet_button("cloud-policy-models-retry", "Retry").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.connections.catalog_error = None;
                                this.load_model_catalog(cx);
                                cx.notify();
                            }),
                        ),
                    ),
            );
        } else if shown == 0 {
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
            .p(px(0.))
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
                    .p(px(6.))
                    .border_b_1()
                    .border_color(s::card_border())
                    .child(form::line_field(connections.model_search.clone())),
            )
            .child(
                div()
                    .id("cloud-policy-models-list")
                    .max_h(px(320.))
                    .overflow_y_scroll()
                    .p(px(4.))
                    .child(list),
            )
    }
}
