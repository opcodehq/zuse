//! The quiet mark in the sidebar while Zuse keeps a computer awake. Its menu
//! lists the chats it is for and has the setting.
use super::*;
use crate::settings::keep_awake::{Computer, choice};
use zuse_protocol::keep_awake::KeepAwakeWhen;

/// Five chats and a half, so a longer list shows that it goes on.
const CHATS_HEIGHT: f32 = 193.0;
const MENU_WIDTH: f32 = 264.0;

fn keeping_awake(computers: &[Computer], cx: &App) -> String {
    match computers {
        [only] if only.key == crate::computers::LOCAL => {
            tr(cx, msg::native::keep_awake_this_computer)
        }
        [only] => tr(cx, |l| {
            msg::native::keep_awake_computer(l, only.label.as_str())
        }),
        several => tr(cx, |l| {
            msg::native::keep_awake_computers_plural(l, several.len() as i64)
        }),
    }
}

fn menu_card(theme: &Theme) -> gpui::Div {
    popover::popover_card(theme)
        .w(px(MENU_WIDTH))
        .flex()
        .flex_col()
        .gap(px(2.0))
}

fn menu_item(id: SharedString, label: SharedString, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    popover::menu_row(theme, false, id.clone())
        .id(id)
        .role(gpui::Role::MenuItem)
        .aria_label(label)
        .tab_index(0)
        .flex_none()
        .focus_visible(|s| s.bg(crate::theme::card_selected_bg()))
}

impl Shell {
    /// The computers the setting covers: every one that is connected.
    pub(super) fn keep_awake_computers(&self, cx: &App) -> Vec<Computer> {
        self.settings_computers(cx)
            .into_iter()
            .filter(|computer| computer.online || computer.key == crate::computers::LOCAL)
            .filter_map(|computer| {
                Some(Computer {
                    state: self.computer_state(&computer.key)?,
                    key: computer.key,
                    label: computer.label,
                })
            })
            .collect()
    }

    pub(super) fn close_keep_awake_menu(&mut self, cx: &mut Context<Self>) {
        if self.keep_awake_menu.begin_close() {
            self.keep_awake_submenus.close_all();
            popover::reap_popup(cx, |shell: &mut Self| &mut shell.keep_awake_menu);
            cx.notify();
        }
    }

    pub(super) fn render_keep_awake_mark(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let mut computers = self.keep_awake_computers(cx);
        // An open menu keeps its computers, and with them the mark, when their
        // work ends under the pointer.
        match self.keep_awake_menu.get() {
            Some(listed) => computers.retain(|computer| listed.contains(&computer.key)),
            None => computers.retain(|computer| {
                let status = computer.state.read(cx).keep_awake();
                status.is_some_and(|status| status.awake())
            }),
        }
        if computers.is_empty() {
            self.keep_awake_menu = Default::default();
            self.keep_awake_submenus.close_all();
            return None;
        }
        let text = SharedString::from(keeping_awake(&computers, cx));
        let open = self.keep_awake_menu.is_open();
        let rail = self.rail_enabled();
        let keys: Vec<_> = computers.iter().map(|c| c.key.clone()).collect();
        let trigger = div()
            .id("keep-awake-mark")
            .debug_selector(|| "keep-awake-mark".into())
            .role(gpui::Role::Button)
            .aria_label(text.clone())
            .aria_expanded(open)
            .when(!open, |el| {
                el.anchored_tooltip(
                    if rail {
                        crate::tooltip::Placement::Beside
                    } else {
                        crate::tooltip::Placement::Below
                    },
                    move |_, cx| {
                        let text = text.clone();
                        cx.new(|_| SurfaceTabTooltip { text }).into()
                    },
                )
            })
            .tab_index(0)
            .size(px(if rail {
                RAIL_FOOTER_BUTTON_SIZE
            } else {
                SIDEBAR_FOOTER_BUTTON_SIZE
            }))
            .flex_none()
            .rounded(px(if rail { 9.0 } else { 8.0 }))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .bg(if open {
                theme.glass_hover()
            } else {
                motion::hover_blend(
                    "keep-awake-mark",
                    theme.glass_hover().opacity(0.0),
                    theme.glass_hover(),
                )
            })
            .on_hover(motion::hover_listener("keep-awake-mark"))
            .focus_visible(|s| s.border_2().border_color(theme.accent))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.keep_awake_menu.note_trigger_press()),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.keep_awake_menu.take_press_was_open() || this.keep_awake_menu.is_open() {
                    this.close_keep_awake_menu(cx);
                } else {
                    this.keep_awake_menu.open(keys.clone());
                }
                cx.notify();
            }))
            .child(
                icon(icons::COFFEE)
                    .size(px(if rail { 18.0 } else { 14.0 }))
                    .text_color(if open {
                        theme.text
                    } else {
                        motion::hover_blend("keep-awake-mark", theme.text_muted, theme.text)
                    }),
            );
        // The menu is the button's neighbour, not its child: a click on a row
        // must not count as a click on the button.
        Some(
            div()
                .relative()
                .flex_none()
                .child(trigger)
                .when(self.keep_awake_menu.get().is_some(), |el| {
                    let closing = self.keep_awake_menu.closing_since();
                    let menu = self.render_keep_awake_menu(&computers, theme, cx);
                    el.child(popover::anchored_menu_above(
                        "keep-awake-popover",
                        menu,
                        closing,
                    ))
                })
                .into_any_element(),
        )
    }

    /// What the computer is awake for and its setting, or with several
    /// computers one submenu each.
    fn render_keep_awake_menu(
        &self,
        computers: &[Computer],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &theme.for_popup();
        let rows = if let [only] = computers {
            self.keep_awake_rows(only, theme, cx)
        } else {
            let level = popover::SubmenuLevel::root("keep-awake-computers", |shell: &mut Self| {
                &mut shell.keep_awake_submenus
            });
            computers
                .iter()
                .enumerate()
                .map(|(index, computer)| {
                    let open = self.keep_awake_submenus.is_open(0, &computer.key);
                    let label = SharedString::from(computer.label.clone());
                    let id = format!("keep-awake-computer-{}", computer.key);
                    let row = popover::menu_row_nav(theme, false, open, id)
                        .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                        .child(popover::submenu_chevron(theme));
                    let panel = open.then(|| {
                        menu_card(theme)
                            .children(self.keep_awake_rows(computer, theme, cx))
                            .into_any_element()
                    });
                    level
                        .trigger(index, computer.key.clone(), row, panel, cx)
                        .role(gpui::Role::MenuItem)
                        .aria_label(label)
                        .aria_expanded(open)
                        .tab_index(0)
                        .into_any_element()
                })
                .collect()
        };
        menu_card(theme)
            .id("keep-awake-menu")
            .debug_selector(|| "keep-awake-menu".into())
            .role(gpui::Role::Menu)
            .on_mouse_down_out(cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                if !this.keep_awake_submenus.contains(event.position) {
                    this.close_keep_awake_menu(cx);
                }
            }))
            .child(popover::menu_heading(theme, &keeping_awake(computers, cx)).truncate())
            .children(rows)
            .into_any_element()
    }

    fn keep_awake_rows(
        &self,
        computer: &Computer,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        if let Some(chats) = self.keep_awake_chats(computer, theme, cx) {
            rows.push(chats);
            rows.push(popover::menu_separator().into_any_element());
        }
        let when = tr(cx, msg::native::keep_awake_when);
        rows.push(popover::menu_heading(theme, &when).into_any_element());
        rows.extend(self.keep_awake_choices(computer, theme, cx));
        rows
    }

    /// The chats that keep `computer` awake. A click opens one.
    fn keep_awake_chats(
        &self,
        computer: &Computer,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = computer.state.read(cx);
        let status = state.keep_awake()?;
        let chats: Vec<_> = state
            .chats
            .iter()
            .filter(|chat| status.chats.contains(&chat.id))
            .map(|chat| {
                let title = tabs::conversation_tab_title(chat.title.as_deref());
                (chat.id.clone(), SharedString::from(title.to_owned()))
            })
            .collect();
        if chats.is_empty() {
            let why = state.kept_awake_for(cx)?;
            return Some(
                div()
                    .px(px(8.0))
                    .py(px(6.0))
                    .text_size(crate::typography::text_sm())
                    .text_color(theme.text)
                    .child(why)
                    .into_any_element(),
            );
        }
        // The list scrolls by itself, so the setting below stays in view.
        Some(
            div()
                .id(SharedString::from(format!(
                    "keep-awake-chats-{}",
                    computer.key
                )))
                .max_h(px(CHATS_HEIGHT))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .children(chats.into_iter().map(|(id, title)| {
                    let key = computer.key.clone();
                    let row = SharedString::from(format!("keep-awake-chat-{id}"));
                    menu_item(row, title.clone(), theme)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.close_keep_awake_menu(cx);
                            this.open_intern_chat_on(&key, id.clone(), cx);
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(SensitiveText::new(title)),
                        )
                }))
                .into_any_element(),
        )
    }

    fn keep_awake_choices(
        &self,
        computer: &Computer,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let status = computer.state.read(cx).keep_awake();
        let chosen = status.map(|status| status.when);
        KeepAwakeWhen::ALL
            .into_iter()
            .map(|when| {
                let label = SharedString::from(choice(when, cx));
                let state = computer.state.clone();
                let row = SharedString::from(format!("keep-awake-{when:?}-{}", computer.key));
                menu_item(row, label.clone(), theme)
                    .role(gpui::Role::MenuItemRadio)
                    .aria_toggled(if chosen == Some(when) {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_keep_awake_menu(cx);
                        let Some(saving) = state.read(cx).choose_keep_awake(when) else {
                            let kind = crate::toast::ToastKind::Error;
                            this.show_notice(kind, "Engine not connected", cx);
                            return;
                        };
                        cx.spawn(async move |this, cx| {
                            if let Err(error) = saving.await {
                                this.update(cx, |this, cx| {
                                    this.show_notice(crate::toast::ToastKind::Error, error, cx);
                                    cx.notify();
                                })
                                .ok();
                            }
                        })
                        .detach();
                    }))
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .when(chosen == Some(when), |row| {
                        row.child(
                            icon(icons::CHECK)
                                .size(px(14.0))
                                .flex_none()
                                .text_color(theme.text_muted),
                        )
                    })
                    .into_any_element()
            })
            .collect()
    }

    /// Every computer of a native fixture says this.
    #[cfg(feature = "project-palette-fixture")]
    pub fn fixture_keep_awake(
        &mut self,
        status: zuse_protocol::keep_awake::KeepAwakeStatus,
        cx: &mut Context<Self>,
    ) {
        for computer in self.computers.iter() {
            computer.client.update(cx, |state, cx| {
                state.apply_keep_awake(status.clone());
                cx.notify();
            });
        }
    }
}
