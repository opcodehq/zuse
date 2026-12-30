//! The quiet mark in the sidebar while Zuse keeps a computer awake. Its card
//! lists the chats it is for and has the setting.
use super::*;
use crate::settings::keep_awake::{Computer, choice};
use crate::settings::plugins::catalog_ui::{activate, segmented_tabs};
use zuse_protocol::keep_awake::KeepAwakeWhen;

const CARD_WIDTH: f32 = 312.0;
/// Five chats and a half, so a longer list shows that it goes on.
const CHATS_HEIGHT: f32 = 188.0;

/// The open card.
pub(super) struct KeepAwakeMenu {
    /// The keys of the computers it is about.
    computers: Vec<String>,
    /// The one whose chats and setting it shows.
    shown: String,
    scroll: gpui::ScrollHandle,
}

/// What the cup is lit for. With every computer free to sleep, it names
/// `shown`.
fn title(computers: &[Computer], shown: &Computer, cx: &App) -> String {
    let mut awake = computers.iter().filter(|computer| is_awake(computer, cx));
    let several = awake.clone().count();
    match awake.next() {
        Some(_) if several > 1 => tr(cx, |l| {
            msg::native::keep_awake_computers_plural(l, several as i64)
        }),
        Some(only) if only.key == crate::computers::LOCAL => {
            tr(cx, msg::native::keep_awake_this_computer)
        }
        Some(only) => tr(cx, |l| {
            msg::native::keep_awake_computer(l, only.label.as_str())
        }),
        None => can_sleep(shown, cx),
    }
}

fn can_sleep(computer: &Computer, cx: &App) -> String {
    if computer.key == crate::computers::LOCAL {
        tr(cx, msg::native::keep_awake_can_sleep)
    } else {
        tr(cx, |l| {
            msg::native::keep_awake_computer_can_sleep(l, computer.label.as_str())
        })
    }
}

fn is_awake(computer: &Computer, cx: &App) -> bool {
    let status = computer.state.read(cx).keep_awake();
    status.is_some_and(|status| status.awake())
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
        // An open card keeps its computers, and with them the mark, when their
        // work ends under the pointer.
        match self.keep_awake_menu.get() {
            Some(menu) => computers.retain(|computer| menu.computers.contains(&computer.key)),
            None => computers.retain(|computer| is_awake(computer, cx)),
        }
        let Some(first) = computers.first() else {
            self.keep_awake_menu = Default::default();
            return None;
        };
        let text = SharedString::from(title(&computers, first, cx));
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
                    this.keep_awake_menu.open(KeepAwakeMenu {
                        computers: keys.clone(),
                        shown: keys[0].clone(),
                        scroll: Default::default(),
                    });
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
        // The card is the button's neighbour, not its child: a click on a row
        // must not count as a click on the button.
        Some(
            div()
                .relative()
                .flex_none()
                .child(trigger)
                .children(
                    self.render_keep_awake_card(&computers, theme, cx)
                        .map(|card| {
                            let closing = self.keep_awake_menu.closing_since();
                            popover::anchored_menu_above("keep-awake-popover", card, closing)
                        }),
                )
                .into_any_element(),
        )
    }

    /// What the computer is awake for, and the setting. Several computers are
    /// tabs.
    fn render_keep_awake_card(
        &self,
        computers: &[Computer],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let menu = self.keep_awake_menu.get()?;
        let theme = &theme.for_popup();
        let selected = computers
            .iter()
            .position(|computer| computer.key == menu.shown)
            .unwrap_or_default();
        let shown = computers.get(selected)?;
        let awake = computers.iter().any(|computer| is_awake(computer, cx));
        let chats = self.keep_awake_chats(shown, &menu.scroll, theme, cx);
        let why = chats.is_none().then(|| {
            let why = shown.state.read(cx).keep_awake_now(cx);
            // With no computer awake, the title says it.
            why.or_else(|| awake.then(|| can_sleep(shown, cx)))
        });
        Some(
            popover::popover_card_flush(theme)
                .w(px(CARD_WIDTH))
                .flex()
                .flex_col()
                .id("keep-awake-menu")
                .debug_selector(|| "keep-awake-menu".into())
                .role(gpui::Role::Dialog)
                .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_keep_awake_menu(cx)))
                .child(
                    div()
                        .px(px(12.0))
                        .pt(px(12.0))
                        .pb(px(8.0))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(icon(icons::COFFEE).size(px(16.0)).flex_none().text_color(
                            if awake {
                                theme.accent
                            } else {
                                theme.text_muted
                            },
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(crate::typography::text_sm())
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(theme.text_strong)
                                .child(title(computers, shown, cx)),
                        ),
                )
                .when(computers.len() > 1, |card| {
                    card.child(self.keep_awake_tabs(computers, selected, theme, cx))
                })
                .children(chats)
                .children(why.flatten().map(|why| {
                    div()
                        .pl(px(36.0))
                        .pr(px(12.0))
                        .pb(px(12.0))
                        .text_size(crate::typography::text_xs())
                        .text_color(theme.text_muted)
                        .child(why)
                }))
                .child(self.keep_awake_setting(shown, theme, cx))
                .into_any_element(),
        )
    }

    fn keep_awake_tabs(
        &self,
        computers: &[Computer],
        selected: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id("keep-awake-computers")
            .role(gpui::Role::TabList)
            .aria_label("Computers")
            .px(px(4.0))
            .pb(px(6.0))
            .flex()
            .flex_wrap()
            .gap(px(2.0))
            .children(computers.iter().enumerate().map(|(index, computer)| {
                let active = index == selected;
                let key = computer.key.clone();
                let id = SharedString::from(format!("keep-awake-computer-{key}"));
                let label = SharedString::from(computer.label.clone());
                let status = computer.state.read(cx).keep_awake();
                let chats = status.map_or(0, |status| status.chats.len());
                let color = if active { theme.text } else { theme.text_muted };
                popover::menu_row(theme, active, id.clone())
                    .id(id)
                    .role(gpui::Role::Tab)
                    .aria_label(label.clone())
                    .aria_selected(active)
                    .tab_index(0)
                    .focus_visible(|s| s.bg(crate::theme::card_selected_bg()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(menu) = this.keep_awake_menu.open_mut() {
                            menu.shown = key.clone();
                            menu.scroll = Default::default();
                            cx.notify();
                        }
                    }))
                    .max_w_full()
                    .gap(px(6.0))
                    .text_size(crate::typography::text_xs())
                    .text_color(color)
                    .when(active, |tab| tab.font_weight(gpui::FontWeight::MEDIUM))
                    .child(
                        icon(if computer.key == crate::computers::LOCAL {
                            icons::MONITOR
                        } else {
                            icons::REMOTE_SERVER
                        })
                        .size(px(14.0))
                        .flex_none()
                        .text_color(color),
                    )
                    .child(div().min_w_0().truncate().child(SensitiveText::new(label)))
                    .when(chats > 0, |tab| {
                        tab.child(
                            div()
                                .flex_none()
                                .text_color(theme.text_muted)
                                .child(chats.to_string()),
                        )
                    })
            }))
            .into_any_element()
    }

    /// The chats that keep `computer` awake, longest at work first, so a stuck
    /// one stands out. A click opens one.
    fn keep_awake_chats(
        &self,
        computer: &Computer,
        scroll: &gpui::ScrollHandle,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let on = self.row_computer(&computer.key, cx)?;
        let state = computer.state.read(cx);
        let status = state.keep_awake()?;
        let mut chats: Vec<_> = state
            .chats
            .iter()
            .filter(|chat| status.chats.contains(&chat.id))
            .map(|chat| {
                let title = tabs::conversation_tab_title(chat.title.as_deref());
                let session = state.session_for(&chat.id);
                (
                    chat.id.clone(),
                    SharedString::from(title.to_owned()),
                    state.space_for_chat(chat).cloned(),
                    session.and_then(|session| session.started_at),
                )
            })
            .collect();
        if chats.is_empty() {
            return None;
        }
        chats.sort_by_key(|(_, _, _, since)| (since.is_none(), *since));
        let now = Utc::now();
        let rows: Vec<_> = chats
            .into_iter()
            .map(|(id, title, space, since)| {
                let artwork = self.project_artwork_on(&on, space.as_ref(), false, cx);
                let row = SharedString::from(format!("keep-awake-chat-{id}"));
                let key = computer.key.clone();
                popover::menu_row(theme, false, row.clone())
                    .id(row)
                    .role(gpui::Role::Button)
                    .aria_label(title.clone())
                    .tab_index(0)
                    .flex_none()
                    .gap(px(8.0))
                    .focus_visible(|s| s.bg(crate::theme::card_selected_bg()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_keep_awake_menu(cx);
                        this.open_intern_chat_on(&key, id.clone(), cx);
                    }))
                    .child(div().size(px(16.0)).flex_none().child(artwork))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(SensitiveText::new(title)),
                    )
                    .children(since.map(|since| {
                        div()
                            .flex_none()
                            .text_size(crate::typography::text_xs())
                            .font_features(crate::typography::tabular())
                            .text_color(theme.text_muted)
                            .child(format_time_ago(since, now))
                    }))
            })
            .collect();
        Some(
            div()
                .pb(px(4.0))
                .child(popover::faded_menu_list(
                    scroll,
                    popover::menu_scroll_list("keep-awake-chats", scroll)
                        .max_h(px(CHATS_HEIGHT))
                        .flex()
                        .flex_col()
                        .children(rows),
                ))
                .into_any_element(),
        )
    }

    /// The setting of `computer`. The card stays open, so its title shows what
    /// a choice does.
    fn keep_awake_setting(
        &self,
        computer: &Computer,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let status = computer.state.read(cx).keep_awake();
        let chosen = status.map(|status| status.when).unwrap_or_default();
        let choices = KeepAwakeWhen::ALL.map(|when| match when {
            KeepAwakeWhen::PluggedIn => tr(cx, msg::native::keep_awake_plugged_in_short),
            when => choice(when, cx),
        });
        let choices: Vec<_> = choices.iter().map(|label| (label.as_str(), None)).collect();
        let selected = KeepAwakeWhen::ALL.iter().position(|when| *when == chosen);
        let label = tr(cx, msg::native::keep_awake_when);
        let shell = cx.weak_entity();
        // The control's own fills are for a page. In dark the card is as bright
        // as its selected segment.
        let dark = theme.appearance.is_dark();
        let track = gpui::black().opacity(if dark { 0.3 } else { 0.05 });
        div()
            .pl(px(12.0))
            .pr(px(8.0))
            .py(px(8.0))
            .rounded_b(px(popover::CARD_RADIUS - 1.0))
            .border_t_1()
            .border_color(crate::theme::hairline(0.08))
            .bg(popover::dialog_footer_fill(theme))
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_x(px(12.0))
            .gap_y(px(6.0))
            .child(
                div()
                    .flex_none()
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.text_muted)
                    .child(label.clone()),
            )
            .child(
                segmented_tabs(
                    theme,
                    "keep-awake-when",
                    &choices,
                    selected.unwrap_or_default(),
                    |index, tab| {
                        let (shell, state) = (shell.clone(), computer.state.clone());
                        let tab = tab
                            .role(gpui::Role::RadioButton)
                            .when(dark && Some(index) == selected, |tab| {
                                tab.bg(crate::theme::card_selected_bg())
                            });
                        activate(tab, move |_, cx| {
                            shell
                                .update(cx, |shell, cx| {
                                    shell.choose_keep_awake(&state, KeepAwakeWhen::ALL[index], cx)
                                })
                                .ok();
                        })
                    },
                )
                .bg(track)
                .id("keep-awake-setting")
                .role(gpui::Role::RadioGroup)
                .aria_label(label),
            )
            .into_any_element()
    }

    fn choose_keep_awake(
        &mut self,
        state: &Entity<AppState>,
        when: KeepAwakeWhen,
        cx: &mut Context<Self>,
    ) {
        let Some(saving) = state.read(cx).choose_keep_awake(when) else {
            let kind = crate::toast::ToastKind::Error;
            self.show_notice(kind, "Engine not connected", cx);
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
    }

    /// Every computer of a native fixture says this. Each chat has worked twice
    /// as long as the next.
    #[cfg(feature = "project-palette-fixture")]
    pub fn fixture_keep_awake(
        &mut self,
        status: zuse_protocol::keep_awake::KeepAwakeStatus,
        cx: &mut Context<Self>,
    ) {
        let now = Utc::now();
        for computer in self.computers.iter() {
            computer.client.update(cx, |state, cx| {
                for (ix, id) in status.chats.iter().rev().enumerate() {
                    let since = now - chrono::Duration::minutes(4 << ix);
                    state.sessions.retain(|session| session.chat_id != *id);
                    state.sessions.push(
                        serde_json::from_value(serde_json::json!({
                            "chatId": id, "deviceId": "local", "status": "working",
                            "startedAt": since, "updatedAt": now,
                            "runningSubagents": 0, "backgroundTasks": [],
                        }))
                        .unwrap(),
                    );
                }
                state.apply_keep_awake(status.clone());
                cx.notify();
            });
        }
    }
}
