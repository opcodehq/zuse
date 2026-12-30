//! The lead's place in the window: its row at the top of the sidebar, the
//! dialog that starts it, and the menu under its name that changes how it
//! works.
use super::intern_avatar::{InternFace, intern_face_in, intern_mascot};
use super::*;
use crate::lead::MODES;
use zuse_protocol::interns::InternAvatar;
use zuse_protocol::lead::{LeadCommand, LeadMode};
use zuse_protocol::presentation::intern_mascots::Mood;

const MENU_WIDTH: f32 = 272.0;
/// Just below the name in the title bar.
const MENU_TOP: f32 = 50.0;

#[derive(Default)]
pub(super) struct LeadUi {
    /// The start dialog, while open: the mode picked in it.
    start: Option<LeadMode>,
    starting: bool,
    /// The mode menu, under the middle of the name at this x.
    menu: popover::Popup<f32>,
}

/// The face the engine gives a new lead (`crates/engine/src/interns/lead.rs`).
fn first_face() -> InternFace {
    InternFace {
        avatar: InternAvatar {
            mascot: "hex".into(),
            color: "violet".into(),
        },
        image: None,
        mood: Mood::Awake,
    }
}

/// A lead that waits for a chat to stop isn't asleep, unless it is off.
pub(super) fn awake(intern: &zuse_protocol::interns::Intern, mut face: InternFace) -> InternFace {
    let on = intern
        .lead
        .as_ref()
        .is_some_and(|lead| lead.mode != LeadMode::Off);
    if on && face.mood == Mood::Resting {
        face.mood = Mood::Awake;
    }
    face
}

impl Shell {
    pub(super) fn render_lead_row(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = self.state.read(cx);
        if !crate::lead::offered(state, cx) || !state.own_interns_loaded() {
            return None;
        }
        let intern = crate::lead::intern(state);
        let face = intern.map_or_else(first_face, |intern| {
            awake(intern, intern_face_in(state, state, intern, cx))
        });
        let waiting = intern.map_or(0, |intern| crate::lead::waiting(intern).len());
        let chat = intern.map(|intern| intern.coordinator_chat_id.clone());
        let active = chat.is_some() && self.front_chat(cx).map(|front| front.chat) == chat;
        let hover = "sidebar-lead";
        let row = div()
            .id("sidebar-lead")
            .debug_selector(|| "sidebar-lead".into())
            .role(gpui::Role::Button)
            .aria_label(if waiting > 0 {
                SharedString::from(format!("Lead, {waiting} to answer"))
            } else {
                "Lead".into()
            })
            .tab_index(0)
            .h(px(40.0))
            .px(px(8.0))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(10.0))
            .rounded(px(10.0))
            .cursor_pointer()
            .bg(if active {
                crate::theme::glass_selected_bg()
            } else {
                crate::motion::hover_blend(
                    hover,
                    theme.glass_hover().opacity(0.),
                    theme.glass_hover(),
                )
            })
            .on_hover(crate::motion::hover_listener(hover.to_owned()))
            .child(intern_mascot(&face, 24.0))
            .child(
                div()
                    .flex_1()
                    .text_size(crate::typography::ui_rems(14.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(if active {
                        theme.text_strong
                    } else {
                        theme.text
                    })
                    .child("Lead"),
            )
            .when(waiting > 0, |row| {
                row.child(
                    div()
                        .debug_selector(|| "sidebar-lead-waiting".into())
                        .flex_none()
                        .min_w(px(20.0))
                        .h(px(20.0))
                        .px(px(6.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(popover::action_fill(theme))
                        .text_color(popover::action_text(theme))
                        .text_size(px(12.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(waiting.to_string()),
                )
            })
            .on_click(cx.listener(move |this, _, _, cx| match &chat {
                Some(chat) => this.open_intern_chat_on(crate::computers::LOCAL, chat.clone(), cx),
                None => {
                    this.lead_ui.start = Some(LeadMode::Ask);
                    cx.notify();
                }
            }));
        Some(div().pt(px(6.0)).child(row).into_any_element())
    }

    /// Tab takes the reply on the lead's card, as the card says, unless it is
    /// walking from one control to the next.
    pub(super) fn take_lead_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.route != Route::Chat || window.focused(cx).is_some_and(|at| at.tab_stop) {
            return false;
        }
        let composer = self.chat(cx).composer().clone();
        composer.update(cx, |composer, cx| composer.take_lead_reply(window, cx))
    }

    pub(super) fn lead_overlay_open(&self) -> bool {
        self.lead_ui.start.is_some() || self.lead_ui.menu.get().is_some()
    }

    /// Escape, or a click outside.
    pub(super) fn dismiss_lead_overlay(&mut self, cx: &mut Context<Self>) -> bool {
        if self.lead_ui.menu.is_open() {
            self.close_lead_menu(cx);
            return true;
        }
        let open = self.lead_ui.start.take().is_some();
        if open {
            cx.notify();
        }
        open
    }

    pub(super) fn open_lead_menu(&mut self, center: f32, cx: &mut Context<Self>) {
        self.lead_ui.menu.open(center);
        cx.notify();
    }

    fn close_lead_menu(&mut self, cx: &mut Context<Self>) {
        if self.lead_ui.menu.begin_close() {
            popover::reap_popup(cx, |shell: &mut Self| &mut shell.lead_ui.menu);
            cx.notify();
        }
    }

    /// Setting its mode the first time also creates it.
    fn start_lead(&mut self, mode: LeadMode, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.lead_ui.starting, true) {
            return;
        }
        let state = self.state.clone();
        let started = crate::lead::tell(&state, LeadCommand::SetMode { mode, model: None }, cx);
        cx.spawn(async move |this, cx| {
            let started = started.await;
            let _ = this.update(cx, |this, cx| {
                this.lead_ui.starting = false;
                match started {
                    Ok(intern) => {
                        this.lead_ui.start = None;
                        this.open_intern_chat_on(
                            crate::computers::LOCAL,
                            intern.coordinator_chat_id,
                            cx,
                        );
                    }
                    Err(error) => crate::toast::error(cx, error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_lead_overlays(
        &mut self,
        viewport: gpui::Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = Theme::of(cx).for_popup();
        let mut overlays = vec![];
        if let Some(center) = self.lead_ui.menu.get().copied() {
            overlays.push(self.render_lead_menu(center, &theme, cx));
        }
        if let Some(mode) = self.lead_ui.start {
            overlays.push(self.render_lead_start(mode, viewport, &theme, cx));
        }
        overlays
    }

    fn render_lead_menu(&self, center: f32, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let state = self.conversation_state(cx);
        let mode = crate::lead::open_in(state.read(cx))
            .and_then(|intern| intern.lead.as_ref())
            .map(|lead| lead.mode);
        let rows = MODES.map(|(value, label, note, glyph)| {
            let on = mode == Some(value);
            let state = state.clone();
            popover::menu_row(theme, on, format!("lead-mode-{label}"))
                .id(SharedString::from(format!("lead-mode-{label}")))
                .debug_selector(move || format!("lead-mode-{label}"))
                .role(gpui::Role::MenuItemRadio)
                .aria_selected(on)
                .child(icon(glyph).size(px(16.0)).text_color(if on {
                    theme.text
                } else {
                    theme.text_muted
                }))
                .child(
                    div().flex_1().flex().flex_col().child(label).child(
                        div()
                            .text_size(px(12.0))
                            .text_color(theme.text_muted)
                            .child(note),
                    ),
                )
                .when(on, |row| {
                    row.child(icon(icons::CHECK).size(px(14.0)).text_color(theme.text))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.close_lead_menu(cx);
                    let command = LeadCommand::SetMode {
                        mode: value,
                        model: None,
                    };
                    let answer = crate::lead::tell(&state, command, cx);
                    cx.spawn(async move |_, cx| {
                        if let Err(error) = answer.await {
                            cx.update(|cx| crate::toast::error(cx, error));
                        }
                    })
                    .detach();
                }))
        });
        let menu = popover::popover_card(theme)
            .id("lead-menu-card")
            .debug_selector(|| "lead-menu".into())
            .role(gpui::Role::Menu)
            .w(px(MENU_WIDTH))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_lead_menu(cx)))
            .children(rows)
            .into_any_element();
        popover::menu_at(
            "lead-menu",
            gpui::point(px((center - MENU_WIDTH / 2.0).max(8.0)), px(MENU_TOP)),
            menu,
            self.lead_ui.menu.closing_since(),
        )
    }

    fn render_lead_start(
        &self,
        mode: LeadMode,
        viewport: gpui::Size<Pixels>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let choices = MODES
            .iter()
            .filter(|(value, ..)| *value != LeadMode::Off)
            .map(|&(value, label, note, glyph)| {
                let on = value == mode;
                div()
                    .id(label)
                    .debug_selector(move || format!("lead-start-{label}"))
                    .role(gpui::Role::RadioButton)
                    .aria_label(label)
                    .aria_selected(on)
                    .tab_index(0)
                    .flex_1()
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .rounded(px(18.0))
                    .bg(theme.text.opacity(0.05))
                    .border(px(1.5))
                    .border_color(if on { theme.text } else { theme.hairline(0.1) })
                    .cursor_pointer()
                    .child(icon(glyph).mb(px(10.0)).size(px(16.0)).text_color(if on {
                        theme.text_strong
                    } else {
                        theme.text_muted
                    }))
                    .child(
                        div()
                            .text_size(px(14.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text_strong)
                            .child(label),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .line_height(px(18.0))
                            .text_color(theme.text_muted)
                            .child(note),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.lead_ui.start = Some(value);
                        cx.notify();
                    }))
            })
            .collect::<Vec<_>>();
        let starting = self.lead_ui.starting;
        let card = popover::dialog_card(theme)
            .id("lead-start")
            .debug_selector(|| "lead-start".into())
            .role(gpui::Role::Dialog)
            .aria_label("Start Lead")
            .w(px(500.0))
            .px(px(30.0))
            .pt(px(36.0))
            .pb(px(24.0))
            .items_center()
            .text_center()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.dismiss_lead_overlay(cx);
            }))
            .child(intern_mascot(&first_face(), 88.0))
            .child(
                div()
                    .mt(px(22.0))
                    .text_size(px(28.0))
                    .line_height(px(34.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text_strong)
                    .child("Never leave a chat waiting"),
            )
            .child(
                div()
                    .mt(px(8.0))
                    .max_w(px(360.0))
                    .text_size(px(15.0))
                    .line_height(px(22.0))
                    .text_color(theme.text_muted)
                    .child(
                        "When one of your chats stops and needs an answer, Lead writes the reply you would.",
                    ),
            )
            .child(
                div()
                    .mt(px(28.0))
                    .w_full()
                    .flex()
                    .gap(px(10.0))
                    .text_left()
                    .children(choices),
            )
            .child(
                div()
                    .id("lead-start-button")
                    .debug_selector(|| "lead-start-button".into())
                    .role(gpui::Role::Button)
                    .aria_label("Start")
                    .tab_index(0)
                    .mt(px(14.0))
                    .w_full()
                    .h(px(44.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .cursor_pointer()
                    .bg(popover::action_fill(theme))
                    .text_color(popover::action_text(theme))
                    .text_size(px(15.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .when(starting, |button| button.opacity(0.6))
                    .hover(|style| style.opacity(0.92))
                    .child(if starting { "Starting…" } else { "Start" })
                    .on_click(cx.listener(move |this, _, _, cx| this.start_lead(mode, cx))),
            )
            .child(
                div()
                    .mt(px(14.0))
                    .text_size(px(12.0))
                    .text_color(theme.text_faint)
                    .child(
                        "Reads your recent replies to learn how you answer. Runs on your own model.",
                    ),
            )
            .into_any_element();
        popover::modal("lead-start-dialog", viewport, card)
    }
}
