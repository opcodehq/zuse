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
                .child(
                    s::row(false)
                        .flex_nowrap()
                        .child(div().w(px(200.)).flex_none().child(kit::title_with_tip(
                            "Allowed models",
                            "Applies to every connection, subscriptions included. Comma separated; leave blank to allow every model.",
                        )))
                        .child(form::line_field(self.connections.allowed_models.clone())),
                );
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
                        allowed.join(", ")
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
