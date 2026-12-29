//! When chats at work keep a computer from sleeping. Each computer's engine
//! owns its own choice, so every connected one has a row.
use std::collections::HashMap;

use gpui::{App, Context, Entity, SharedString, Task, Window, div, prelude::*, px};
use zuse_i18n::messages as msg;
use zuse_protocol::keep_awake::{KeepAwakeWhen, SetKeepAwakeRequest};
use zuse_viewport::privacy::SensitiveText;

use super::widgets;
use crate::computers::LOCAL;
use crate::localization::message as tr;
use crate::state::AppState;
use crate::theme::Theme;

/// A connected computer, by the key and name Settings gives it.
#[derive(Clone, PartialEq)]
pub(crate) struct Computer {
    pub key: String,
    pub label: String,
    pub state: Entity<AppState>,
}

#[derive(Default)]
pub(crate) struct KeepAwakeCard {
    /// This computer first.
    computers: Vec<Computer>,
    menus: HashMap<String, widgets::SelectState>,
    error: Option<String>,
    saving: Option<Task<()>>,
}

fn choice(when: KeepAwakeWhen, cx: &App) -> String {
    match when {
        KeepAwakeWhen::PluggedIn => tr(cx, msg::native::keep_awake_plugged_in),
        KeepAwakeWhen::Always => tr(cx, msg::native::keep_awake_always),
        KeepAwakeWhen::Never => tr(cx, msg::native::keep_awake_never),
    }
}

impl KeepAwakeCard {
    pub(crate) fn set_computers(&mut self, computers: Vec<Computer>) {
        if self.computers != computers {
            self.computers = computers;
            for computer in &self.computers {
                self.menus.entry(computer.key.clone()).or_default();
            }
        }
    }

    fn choose(&mut self, computer: &Computer, when: KeepAwakeWhen, cx: &mut Context<Self>) {
        let Some(engine) = computer.state.read(cx).engine().cloned() else {
            return;
        };
        self.error = None;
        // The engine's watch brings the new choice back.
        self.saving = Some(cx.spawn(async move |this, cx| {
            let params = serde_json::to_value(SetKeepAwakeRequest { when }).unwrap_or_default();
            let result = engine
                .client()
                .call(zuse_rpc::methods::SET_KEEP_AWAKE, params)
                .await;
            this.update(cx, |card, cx| {
                card.saving = None;
                card.error = result.err().map(|error| error.to_string());
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn row(
        &self,
        computer: &Computer,
        copy: gpui::Div,
        first: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let state = computer.state.read(cx);
        let status = state.keep_awake();
        // Another computer without an answer runs an older version, or is a
        // cloud computer, which has a setting of its own.
        if status.is_none() && computer.key != LOCAL {
            return None;
        }
        let now = state.keep_awake_now(cx);
        let offered = status.is_some_and(|status| status.unavailable.is_none());
        let chosen = status.map(|status| status.when).unwrap_or_default();
        let copy = copy.when_some(now, |copy, now| {
            copy.child(widgets::meta_line(
                theme,
                vec![
                    div()
                        .debug_selector(|| "keep-awake-now".into())
                        .child(SensitiveText::new(now))
                        .into_any_element(),
                ],
            ))
        });
        let menu = self.menus.get(&computer.key)?;
        let key = computer.key.clone();
        let target = computer.clone();
        let select = widgets::select(
            SharedString::from(format!("keep-awake-{}", computer.key)),
            tr(cx, msg::native::keep_awake),
            theme,
            move |card: &mut Self| card.menus.entry(key.clone()).or_default(),
        )
        .options(
            KeepAwakeWhen::ALL.map(|when| widgets::SelectOption::new(choice(when, cx))),
            KeepAwakeWhen::ALL
                .iter()
                .position(|when| *when == chosen)
                .unwrap_or_default(),
        )
        .width(160.0)
        .on_select(move |card, index, _, cx| {
            if let Some(when) = KeepAwakeWhen::ALL.get(index) {
                card.choose(&target, *when, cx);
            }
        });
        let control = if offered {
            select.render(menu, cx).into_any_element()
        } else {
            widgets::select_trigger(theme, "keep-awake-unavailable", false)
                .w(px(160.0))
                .opacity(0.5)
                .cursor_default()
                .tab_stop(false)
                .child(widgets::select_value(if status.is_some() {
                    choice(chosen, cx)
                } else {
                    String::new()
                }))
                .child(widgets::select_chevron(theme, false))
                .into_any_element()
        };
        Some(widgets::card_row(theme, first).child(copy).child(control))
    }
}

impl Render for KeepAwakeCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = &Theme::of(cx).for_settings_surface();
        let title = tr(cx, msg::native::keep_awake);
        let detail = tr(cx, msg::native::keep_awake_detail);
        let several = self
            .computers
            .iter()
            .filter(|computer| {
                computer.key == LOCAL || computer.state.read(cx).keep_awake().is_some()
            })
            .count()
            > 1;
        let mut card = widgets::section_card(theme).mt_0().when(several, |card| {
            card.child(
                widgets::card_row(theme, true).child(widgets::row_copy(theme, &title, &detail)),
            )
        });
        for computer in &self.computers {
            let copy = if several {
                widgets::row_copy(theme, &computer.label, "")
            } else {
                widgets::row_copy(theme, &title, &detail)
            };
            card = card.children(self.row(computer, copy, !several, theme, cx));
        }
        widgets::group(theme, tr(cx, msg::native::keep_awake_group), "")
            .child(card)
            .when_some(self.error.clone(), |el, error| {
                el.child(widgets::error_strip(theme, error))
            })
    }
}
