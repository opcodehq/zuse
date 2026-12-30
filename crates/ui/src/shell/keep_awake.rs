//! The quiet mark in the sidebar while Zuse keeps a computer awake. Its card
//! lists the chats it is for and has the setting.
use super::*;
use crate::edge_fade::edge_faded;
use crate::settings::keep_awake::Computer;
use crate::settings::plugins::catalog_ui::{activate, segmented_tabs};
use zuse_protocol::keep_awake::KeepAwakeWhen;
use zuse_viewport::cloud_settings::kit::info_glyph;
use zuse_viewport::privacy::with_dots;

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
    switch_scroll: gpui::ScrollHandle,
}

/// Whether `computer` is awake, in words.
fn title(computer: &Computer, cx: &App) -> String {
    let local = computer.key == crate::computers::LOCAL;
    let name = computer.label.as_str();
    match (is_awake(computer, cx), local) {
        (true, true) => tr(cx, msg::native::keep_awake_this_computer),
        (true, false) => tr(cx, |l| msg::native::keep_awake_computer(l, name)),
        (false, true) => tr(cx, msg::native::keep_awake_can_sleep),
        (false, false) => tr(cx, |l| msg::native::keep_awake_computer_can_sleep(l, name)),
    }
}

fn is_awake(computer: &Computer, cx: &App) -> bool {
    let status = computer.state.read(cx).keep_awake();
    status.is_some_and(|status| status.awake())
}

/// Steaming while a computer is awake, cold when it can sleep.
fn render_cup(key: &'static str, awake: bool, size: f32, tint: gpui::Hsla) -> AnyElement {
    if awake {
        crate::hot_coffee::hot_coffee(key, size, tint).into_any_element()
    } else {
        icon(icons::COFFEE)
            .size(px(size))
            .flex_none()
            .text_color(tint)
            .into_any_element()
    }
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
        let text = SharedString::from(match computers.as_slice() {
            [] => {
                self.keep_awake_menu = Default::default();
                return None;
            }
            [only] => title(only, cx),
            several => tr(cx, |l| {
                msg::native::keep_awake_computers_plural(l, several.len() as i64)
            }),
        });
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
                        switch_scroll: Default::default(),
                    });
                }
                cx.notify();
            }))
            .child(render_cup(
                "keep-awake-mark-cup",
                computers.iter().any(|computer| is_awake(computer, cx)),
                if rail { 18.0 } else { 14.0 },
                if open {
                    theme.text
                } else {
                    motion::hover_blend("keep-awake-mark", theme.text_muted, theme.text)
                },
            ));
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

    /// A switch between several computers, and below it all about the one it
    /// shows: whether that is awake, for which chats, and its own setting.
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
        let awake = is_awake(shown, cx);
        let cup = if awake {
            theme.accent
        } else {
            theme.text_muted
        };
        let chats = self.keep_awake_chats(shown, &menu.scroll, theme, cx);
        let why = match chats {
            Some(_) => None,
            None => shown.state.read(cx).keep_awake_now(cx),
        };
        Some(
            popover::popover_card_flush(theme)
                .w(px(CARD_WIDTH))
                .flex()
                .flex_col()
                .id("keep-awake-menu")
                .debug_selector(|| "keep-awake-menu".into())
                .role(gpui::Role::Dialog)
                .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_keep_awake_menu(cx)))
                .when(computers.len() > 1, |card| {
                    card.child(self.keep_awake_computer_switch(
                        computers,
                        selected,
                        &menu.switch_scroll,
                        theme,
                        cx,
                    ))
                })
                .child(
                    div()
                        .px(px(12.0))
                        .pt(px(12.0))
                        .pb(px(8.0))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(render_cup("keep-awake-card-cup", awake, 16.0, cup))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(crate::typography::text_sm())
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(theme.text_strong)
                                .child(title(shown, cx)),
                        ),
                )
                .children(chats)
                .children(why.map(|why| {
                    div()
                        .pl(px(36.0))
                        .pr(px(12.0))
                        .pb(px(10.0))
                        .text_size(crate::typography::text_xs())
                        .text_color(theme.text_muted)
                        .child(why)
                }))
                .child(self.keep_awake_setting(shown, theme, cx))
                .into_any_element(),
        )
    }

    fn keep_awake_computer_switch(
        &self,
        computers: &[Computer],
        selected: usize,
        scroll: &gpui::ScrollHandle,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tabs: Vec<_> = computers
            .iter()
            .map(|computer| {
                let status = computer.state.read(cx).keep_awake();
                let chats = status.map_or(0, |status| status.chats.len());
                let name = with_dots(&computer.label, cx);
                (name, (chats > 0).then_some(chats))
            })
            .collect();
        let tabs: Vec<_> = tabs
            .iter()
            .map(|(name, chats)| (name.as_str(), *chats))
            .collect();
        // The control's own fills are for a page. In dark the card is as bright
        // as its selected segment.
        let dark = theme.appearance.is_dark();
        let track = gpui::black().opacity(if dark { 0.3 } else { 0.05 });
        let shell = cx.weak_entity();
        div()
            .px(px(8.0))
            .pt(px(8.0))
            .child(
                edge_faded(
                    20.0,
                    false,
                    false,
                    segmented_tabs(
                        theme,
                        "keep-awake-computer",
                        &tabs,
                        selected,
                        |index, tab| {
                            let (shell, key) = (shell.clone(), computers[index].key.clone());
                            let tab = tab
                                .flex_1()
                                .justify_center()
                                .whitespace_nowrap()
                                .when(dark && index == selected, |tab| {
                                    tab.bg(crate::theme::card_selected_bg())
                                });
                            activate(tab, move |_, cx| {
                                shell
                                    .update(cx, |shell, cx| {
                                        if let Some(menu) = shell.keep_awake_menu.open_mut() {
                                            menu.shown = key.clone();
                                            menu.scroll = Default::default();
                                            menu.switch_scroll.scroll_to_item(index);
                                            cx.notify();
                                        }
                                    })
                                    .ok();
                            })
                        },
                    )
                    .bg(track)
                    .id("keep-awake-computers")
                    .role(gpui::Role::TabList)
                    .aria_label("Computers")
                    .overflow_x_scroll()
                    .track_scroll(scroll),
                )
                .fade_left(true)
                .fade_right(true)
                .fade_scroll_x(scroll),
            )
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

    /// The setting of `computer` as two switches. They stay at the card's foot,
    /// which does not move when the chats above them go.
    fn keep_awake_setting(
        &self,
        computer: &Computer,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let status = computer.state.read(cx).keep_awake();
        let when = status.map(|status| status.when).unwrap_or_default();
        let on = when != KeepAwakeWhen::Never;
        let on_battery = when == KeepAwakeWhen::Always;
        let switches = [
            (
                tr(cx, msg::native::keep_awake_when),
                tr(cx, msg::native::keep_awake_when_detail),
                on,
                true,
                if on {
                    KeepAwakeWhen::Never
                } else {
                    KeepAwakeWhen::PluggedIn
                },
            ),
            (
                tr(cx, msg::native::keep_awake_also_on_battery),
                tr(cx, msg::native::keep_awake_also_on_battery_detail),
                on_battery,
                on,
                if on_battery {
                    KeepAwakeWhen::PluggedIn
                } else {
                    KeepAwakeWhen::Always
                },
            ),
        ];
        div()
            .mt(px(2.0))
            .p(px(4.0))
            .border_t_1()
            .border_color(crate::theme::hairline(0.08))
            .flex()
            .flex_col()
            .children(switches.into_iter().enumerate().map(
                |(index, (label, detail, on, enabled, next))| {
                    // One key per computer, so a switch doesn't slide when
                    // the card turns to another.
                    let id =
                        SharedString::from(format!("keep-awake-switch-{index}-{}", computer.key));
                    let label = SharedString::from(label);
                    let state = computer.state.clone();
                    let strength = if enabled { 1.0 } else { 0.4 };
                    let hint =
                        info_glyph(label.clone(), detail.clone(), theme.text_muted.opacity(0.7));
                    // Away from the other switch.
                    let hint = if index == 0 {
                        hint.tip_above(detail)
                    } else {
                        hint.tip(detail)
                    };
                    let row = popover::menu_row(theme, false, id.clone())
                        .id(id.clone())
                        .h(px(30.0))
                        .py(px(0.0))
                        .role(gpui::Role::Switch)
                        .aria_label(label.clone())
                        .aria_toggled(if on {
                            gpui::Toggled::True
                        } else {
                            gpui::Toggled::False
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .opacity(strength)
                                        .child(label.clone()),
                                )
                                // Asking what a switch does must not flip it.
                                .child(hint.on_click(|_, _, cx| cx.stop_propagation())),
                        )
                        .child(
                            div()
                                .flex_none()
                                .opacity(strength)
                                .child(crate::settings::widgets::toggle_switch(theme, on, id)),
                        );
                    if enabled {
                        row.tab_index(0)
                            .focus_visible(|s| s.bg(crate::theme::card_selected_bg()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.choose_keep_awake(&state, next, cx)
                            }))
                    } else {
                        row.bg(crate::theme::wash(0.0)).cursor_default()
                    }
                },
            ))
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

    /// What each computer of a native fixture says, this one first. Each chat
    /// has worked twice as long as the next.
    #[cfg(feature = "project-palette-fixture")]
    pub fn fixture_keep_awake(
        &mut self,
        statuses: Vec<zuse_protocol::keep_awake::KeepAwakeStatus>,
        cx: &mut Context<Self>,
    ) {
        let now = Utc::now();
        for (computer, status) in self.computers.iter().zip(statuses) {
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
                state.apply_keep_awake(status);
                cx.notify();
            });
        }
    }
}
