//! When a long chat that sits idle is compacted. The engine owns the choice.
use gpui::{App, Context, Entity, Task, Window, div, prelude::*};
use zuse_i18n::messages as msg;
use zuse_protocol::compact_idle::{CompactIdleSettings, CompactIdleWhen};
use zuse_rpc::methods;

use super::widgets;
use crate::localization::message as tr;
use crate::state::{AppState, EngineHandle};
use crate::theme::Theme;

const CHOICES: [CompactIdleWhen; 3] = [
    CompactIdleWhen::OnReturn,
    CompactIdleWhen::BeforeExpiry,
    CompactIdleWhen::Never,
];

pub(super) struct CompactIdleCard {
    state: Entity<AppState>,
    engine: Option<EngineHandle>,
    /// Absent until the engine answers, and from one that predates this.
    saved: Option<CompactIdleSettings>,
    menu: widgets::SelectState,
    error: Option<String>,
    task: Option<Task<()>>,
}

fn choice(when: CompactIdleWhen, cx: &App) -> String {
    match when {
        CompactIdleWhen::OnReturn => tr(cx, msg::native::compact_idle_on_return),
        CompactIdleWhen::BeforeExpiry => tr(cx, msg::native::compact_idle_before_expiry),
        CompactIdleWhen::Never => tr(cx, msg::native::compact_idle_never),
    }
}

/// What the choice does.
fn now(when: CompactIdleWhen, cx: &App) -> Option<String> {
    match when {
        CompactIdleWhen::OnReturn => Some(tr(cx, msg::native::compact_idle_on_return_detail)),
        CompactIdleWhen::BeforeExpiry => {
            Some(tr(cx, msg::native::compact_idle_before_expiry_detail))
        }
        CompactIdleWhen::Never => None,
    }
}

impl CompactIdleCard {
    pub fn new(state: Entity<AppState>) -> Self {
        Self {
            state,
            engine: None,
            saved: None,
            menu: Default::default(),
            error: None,
            task: None,
        }
    }

    /// Read the choice, or save a new one.
    fn request(&mut self, choose: Option<CompactIdleWhen>, cx: &mut Context<Self>) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        self.error = None;
        self.task = Some(cx.spawn(async move |this, cx| {
            let client = engine.client();
            let answer = match choose {
                Some(when) => {
                    let params =
                        serde_json::to_value(CompactIdleSettings { when }).unwrap_or_default();
                    client.call_as(methods::SET_COMPACT_IDLE, params).await
                }
                None => {
                    client
                        .call_as(methods::GET_COMPACT_IDLE, serde_json::json!({}))
                        .await
                }
            };
            this.update(cx, |card, cx| {
                card.task = None;
                match answer {
                    Ok(saved) => card.saved = Some(saved),
                    Err(error) if choose.is_some() => card.error = Some(error.to_string()),
                    Err(_) => card.saved = None,
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }
}

impl Render for CompactIdleCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let connected = self.state.read(cx).engine().cloned();
        let same = match (&connected, &self.engine) {
            (Some(next), Some(previous)) => next.same_connection(previous),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.engine = connected;
            self.saved = None;
            self.request(None, cx);
        }
        let Some(CompactIdleSettings { when }) = self.saved else {
            return div();
        };
        let theme = &Theme::of(cx).for_settings_surface();
        let title = tr(cx, msg::native::compact_idle);
        let detail = tr(cx, msg::native::compact_idle_detail);
        let copy =
            widgets::row_copy(theme, &title, &detail).when_some(now(when, cx), |copy, now| {
                copy.child(widgets::meta_line(
                    theme,
                    vec![div().child(now).into_any_element()],
                ))
            });
        let select = widgets::select("compact-idle", title, theme, |card: &mut Self| {
            &mut card.menu
        })
        .options(
            CHOICES.map(|when| widgets::SelectOption::new(choice(when, cx))),
            CHOICES
                .iter()
                .position(|one| *one == when)
                .unwrap_or_default(),
        )
        .width(210.0)
        .on_select(|card, index, _, cx| card.request(CHOICES.get(index).copied(), cx));
        widgets::group(theme, tr(cx, msg::native::compact_idle_group), "")
            .child(
                widgets::section_card(theme).mt_0().child(
                    widgets::card_row(theme, true)
                        .child(copy)
                        .child(select.render(&self.menu, cx)),
                ),
            )
            .when_some(self.error.clone(), |el, error| {
                el.child(widgets::error_strip(theme, error))
            })
    }
}
