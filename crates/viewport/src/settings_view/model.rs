use super::*;

impl WorkspaceView {
    pub(super) fn default_model_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        use super::model_picker::TriggerBounds;
        let model_bounds = self.picker_menu.trigger.clone();
        let model_bounds_measure = model_bounds.clone();
        let permission_bounds = TriggerBounds::default();
        let permission_bounds_measure = permission_bounds.clone();
        let provider = self.preferences.default_provider.as_deref();
        let model = provider.and_then(|provider| self.preferences.default_models.get(provider));
        let label = model
            .and_then(|id| {
                provider
                    .and_then(|provider| self.picker_catalog.providers.get(provider))
                    .and_then(|catalog| catalog.models.iter().find(|model| model.id == *id))
            })
            .map(|model| model.label.as_str())
            .or_else(|| model.map(String::as_str).filter(|id| *id != "default"))
            .unwrap_or("Agent default")
            .to_owned();
        let trigger = column()
            .relative()
            .w(px(256.))
            .child(
                canvas(
                    move |bounds, _, _| model_bounds_measure.set(Some(bounds)),
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(
                s::button("settings-default-model", "")
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .w_full()
                    .px(px(10.))
                    .text_size(px(12.))
                    .justify_between()
                    .role(Role::ComboBox)
                    .aria_label(format!("Default model: {label}"))
                    .aria_expanded(
                        self.model_picker
                            && self.picker_target == model_picker::PickerTarget::Defaults,
                    )
                    .track_focus(&self.default_model_focus)
                    .tab_index(0)
                    .child(
                        row()
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .when_some(provider, |view, provider| {
                                view.child(
                                    icon(crate::shell::agent_icon(provider, Some(&label)))
                                        .size(px(14.)),
                                )
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(label),
                            ),
                    )
                    .child(icon("alt-arrow-down").size(px(14.)))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_settings_model_picker(
                            model_picker::PickerTarget::Defaults,
                            window,
                            cx,
                        );
                        this.default_permission_menu = false;
                        if !this.model_picker {
                            window.focus(&this.default_model_focus, cx);
                        }
                        cx.notify();
                    })),
            )
            .when(
                self.model_picker && self.picker_target == model_picker::PickerTarget::Defaults,
                |view| {
                    view.child(
                        deferred(self.composer_picker(cx, Some(model_bounds.clone()))).priority(1),
                    )
                },
            );
        use zuse_protocol::presentation::PermissionMode;
        let selected = self.preferences.default_permission_mode;
        let permission = column()
            .id("default-permission-control")
            .track_focus(&self.default_permission_focus)
            .on_key_down(cx.listener(Self::on_default_permission_key))
            .relative()
            .child(
                canvas(
                    move |bounds, _, _| permission_bounds_measure.set(Some(bounds)),
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(
                s::button("settings-default-permission", selected.label())
                    .w(px(256.))
                    .px(px(10.))
                    .text_size(px(12.))
                    .justify_between()
                    .role(Role::ComboBox)
                    .tab_index(0)
                    .aria_label(tr(cx, msg::settings::settings_page_default_permission_mode))
                    .aria_expanded(self.default_permission_menu)
                    .child(icon("alt-arrow-down").size(px(14.)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&this.default_permission_focus, cx);
                        this.default_permission_active = PermissionMode::ALL
                            .iter()
                            .position(|mode| *mode == selected)
                            .unwrap_or(0);
                        this.default_permission_menu = !this.default_permission_menu;
                        this.model_picker = false;
                        cx.notify();
                    })),
            )
            .when(self.default_permission_menu, |view| {
                view.child(
                    deferred(
                        column()
                            .id("default-permission-options")
                            .on_mouse_down_out(cx.listener(
                                move |this, event: &MouseDownEvent, window, cx| {
                                    if !permission_bounds
                                        .get()
                                        .is_some_and(|bounds| bounds.contains(&event.position))
                                    {
                                        this.default_permission_menu = false;
                                        window.focus(&this.default_permission_focus, cx);
                                        cx.notify();
                                    }
                                },
                            ))
                            .role(Role::ListBox)
                            .absolute()
                            .top_full()
                            .right_0()
                            .mt_1()
                            .w(px(256.))
                            .p_1()
                            .rounded(px(10.))
                            .border_1()
                            .border_color(rgb(BORDER))
                            .bg(s::card_bg())
                            .shadow_lg()
                            .occlude()
                            .children(PermissionMode::ALL.into_iter().enumerate().map(
                                |(index, mode)| {
                                    row()
                                        .id(("default-permission-mode", index))
                                        .role(Role::ListBoxOption)
                                        .aria_selected(selected == mode)
                                        .when(self.default_permission_active == index, |view| {
                                            view.bg(s::frame_bg())
                                        })
                                        .cursor_pointer()
                                        .h(px(28.))
                                        .px_2()
                                        .gap_2()
                                        .rounded(px(7.))
                                        .text_size(px(12.))
                                        .hover(|view| view.bg(s::frame_bg()))
                                        .child(div().flex_1().child(mode.label()))
                                        .when(selected == mode, |view| {
                                            view.child(icon("check").size(px(14.)))
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.preferences.default_permission_mode = mode;
                                            this.default_permission_menu = false;
                                            this.save_preferences();
                                            cx.notify();
                                        }))
                                },
                            )),
                    )
                    .priority(1),
                )
            });
        let description = provider
            .and_then(|id| self.providers.iter().find(|provider| provider["id"] == id))
            .and_then(|provider| provider["name"].as_str())
            .map(|name| format!("Model for new chats · {name}"))
            .unwrap_or_else(|| "Model for new chats.".into());
        let card = s::card()
            .child(s::setting_row(true).child(s::details(tr(cx, msg::settings::settings_page_default_model), description)).child(trigger))
            .child(s::setting_row(false).child(s::details(tr(cx, msg::settings::settings_page_default_permission_mode), tr(cx, msg::settings::settings_page_how_new_chats_handle_tool_calls_each_chat_can_override_this_from_the_c))).child(permission));
        column()
            .child(s::frame().child(s::header(tr(cx, msg::settings::settings_page_chat_defaults), tr(cx, msg::settings::settings_page_these_choices_apply_when_you_start_a_new_chat_you_can_still_change_eit))).child(card))
            .into_any_element()
    }
    pub(super) fn on_default_permission_key(
        &mut self,
        event: &KeyDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use zuse_protocol::presentation::PermissionMode;
        match event.keystroke.key.as_str() {
            "escape" => self.default_permission_menu = false,
            "enter" | "space" if !event.is_held => {
                if self.default_permission_menu {
                    self.preferences.default_permission_mode =
                        PermissionMode::ALL[self.default_permission_active];
                    self.save_preferences();
                } else {
                    self.default_permission_active = PermissionMode::ALL
                        .iter()
                        .position(|mode| *mode == self.preferences.default_permission_mode)
                        .unwrap_or(0);
                }
                self.default_permission_menu = !self.default_permission_menu;
            }
            "up" | "down" if self.default_permission_menu => {
                let count = PermissionMode::ALL.len();
                self.default_permission_active = if event.keystroke.key == "up" {
                    (self.default_permission_active + count - 1) % count
                } else {
                    (self.default_permission_active + 1) % count
                };
            }
            "home" if self.default_permission_menu => self.default_permission_active = 0,
            "end" if self.default_permission_menu => {
                self.default_permission_active = PermissionMode::ALL.len() - 1
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
}
