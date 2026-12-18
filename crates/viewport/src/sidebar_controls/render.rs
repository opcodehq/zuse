use super::*;

impl Render for SidebarControls {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.restore_usage_focus) {
            window.focus(&self.usage_focus, cx);
        }
        let loading = self.properties.account.is_none();
        let signed_in = self.owner.is_some();
        let signing_in = self.pending("signin")
            || self
                .properties
                .account
                .as_ref()
                .is_some_and(|a| a["login"].is_object());
        let stacked = self.stacked;
        let disabled = loading
            || signing_in
            || !self.properties.available
            || self.pending("signin")
            || (signed_in && self.subscribed.is_none() && self.plan_error.is_none());
        let label = if loading {
            tr(cx, msg::native::loading_account)
        } else if !self.properties.available {
            tr(cx, msg::native::account_unavailable)
        } else if signing_in {
            "Signing in".to_owned()
        } else {
            account_plan_label(signed_in, self.subscribed, self.plan_error.is_some()).to_owned()
        };
        let upgrade = signed_in && self.subscribed == Some(false) && self.plan_error.is_none();
        let tip = self
            .account_error
            .as_ref()
            .or(self.plan_error.as_ref())
            .cloned()
            .unwrap_or_else(|| {
                if upgrade {
                    "Free plan · Upgrade to Cloud".to_owned()
                } else {
                    label.to_owned()
                }
            });
        // Signed in, the compact workspace switcher takes the account button's slot.
        let switcher = if signed_in {
            self.workspace_switcher(cx)
        } else {
            None
        };
        let switcher_shown = switcher.is_some();
        let account = footer_button("sidebar-account", label.clone())
            .debug_selector(|| "sidebar-account".into())
            .min_w_0()
            .flex_shrink_1()
            .aria_description(tip.clone())
            .map(|v| {
                if stacked {
                    v.tip_beside(tip.clone())
                } else {
                    v.tip(tip.clone())
                }
            })
            .track_focus(&self.account_focus.clone().tab_stop(!disabled))
            .tab_index(if disabled { -1 } else { 0 })
            .when(disabled, |v| v.opacity(0.5).cursor_default())
            .when(signed_in && !stacked, |v| {
                v.px(px(8.))
                    .gap(px(6.))
                    .text_size(px(11.))
                    .font_weight(FontWeight::MEDIUM)
            })
            .when(upgrade && !stacked, |v| {
                v.h(px(22.))
                    .border_1()
                    .border_dashed()
                    .border_color(palette::rgb(crate::shell::MUTED).opacity(0.6))
                    .rounded(px(4.))
                    .text_size(px(11.))
            })
            .when(stacked, |v| {
                v.size(px(STACKED_SIZE))
                    .child(icon(if signed_in { "cloud" } else { "login" }).size(px(18.)))
            })
            .when(!stacked, |v| {
                v.when(!signed_in, |v| {
                    v.child(icon("login").size(px(16.)).flex_none())
                })
                .when(label == "Cloud", |v| v.child(icon("cloud").size(px(14.))))
                .child(div().relative().min_w_0().truncate().child(if upgrade {
                    label.to_uppercase()
                } else {
                    label
                }))
            })
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                    this.account_action(cx);
                    cx.stop_propagation();
                }
            }))
            .on_click(cx.listener(|this, _, _, cx| this.account_action(cx)));
        let mut usage = footer_button("sidebar-usage", "Usage limits")
            .debug_selector(|| "sidebar-usage".into())
            .when(!self.usage_open && !stacked, |v| v.tip("Usage limits"))
            .when(!self.usage_open && stacked, |v| {
                v.tip_beside("Usage limits")
            })
            .when(!stacked, |v| v.w(px(28.)))
            .when(stacked, |v| v.size(px(STACKED_SIZE)))
            .relative()
            .track_focus(&self.usage_focus)
            .aria_expanded(self.usage_open)
            .child(icon("analytics").size(px(if stacked { 18. } else { 16. })))
            .child({
                let measured = self.usage_bounds.clone();
                canvas(
                    move |bounds, _, _| measured.set(Some(bounds)),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
            })
            .on_hover(cx.listener(|this, hovered, _, cx| {
                if *hovered {
                    this.load_usage(false, cx);
                }
            }))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if matches!(e.keystroke.key.as_str(), "enter" | "space" | "up" | "down") {
                    let opening = !this.usage_open;
                    this.toggle(window, cx);
                    if opening {
                        this.active = if e.keystroke.key == "up" {
                            usage_providers(&this.accounts).count() + 1
                        } else {
                            0
                        };
                    }
                    cx.stop_propagation();
                }
            }))
            .on_click(cx.listener(|this, _, window, cx| this.toggle(window, cx)));
        if self.usage_open {
            // Match the menu positioner's fallback alignment when the trailing
            // anchor would put the popup outside the window's left edge.
            let leading = self
                .usage_bounds
                .get()
                .is_some_and(|bounds| f32::from(bounds.right()) < 296.);
            usage = usage.child(
                div()
                    .absolute()
                    .bottom_full()
                    .when(leading, |v| v.left_0())
                    .when(!leading, |v| v.right_0())
                    .child(deferred(
                        anchored()
                            .anchor(if leading {
                                Anchor::BottomLeft
                            } else {
                                Anchor::BottomRight
                            })
                            .offset(point(px(0.), px(-4.)))
                            .snap_to_window_with_margin(px(8.))
                            .child(self.usage_menu(cx)),
                    )),
            );
        }

        let account_shown = crate::cloud_gate::enabled()
            && !switcher_shown
            && !(signed_in && self.subscribed.is_none() && self.plan_error.is_none());
        if stacked {
            return div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.))
                .child(usage)
                .when(account_shown, |v| v.child(account))
                .children(switcher);
        }
        div()
            .w_full()
            .min_w_0()
            .h(px(28.))
            .flex()
            .items_center()
            .gap(px(2.))
            .when(account_shown, |v| v.child(account))
            .when_some(switcher, |v, switcher| v.child(switcher))
            .child(div().flex_1())
            .child(usage)
            .child(
                div()
                    .id("sidebar-working-agents")
                    .debug_selector(|| "sidebar-working-agents".into())
                    .role(Role::Status)
                    .aria_label(format!("{} agents working", self.properties.working))
                    .h(px(28.))
                    .flex_none()
                    .min_w(px(28.))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .text_size(px(14.))
                    .line_height(px(14.))
                    .text_color(palette::rgb(crate::shell::MUTED))
                    .child(icon("bot").size(px(14.)))
                    .child(if self.properties.available {
                        self.properties.working.to_string()
                    } else {
                        "—".into()
                    }),
            )
    }
}
