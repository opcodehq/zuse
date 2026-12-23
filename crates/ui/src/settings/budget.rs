//! The monthly budget in settings: this computer's on General, a shared
//! workspace's on Billing. Both read the status this computer's engine
//! streams and save through it.
use gpui::{AppContext as _, Context, Entity, Render, Window, div, prelude::*, px};
use zuse_protocol::budget::BudgetStatus;
use zuse_protocol::methods;
use zuse_viewport::budgets::card::{BudgetCard, Save};

use crate::settings::widgets;
use crate::state::AppState;
use crate::theme::Theme;

/// A budget form that follows `state` and saves to its engine.
pub(super) fn card<T: 'static>(
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut Context<T>,
) -> Entity<BudgetCard> {
    let state = crate::computers::this_computer_state(cx).unwrap_or_else(|| state.clone());
    let card = cx.new(|cx| BudgetCard::new(window, cx));
    let read = |state: &Entity<AppState>, card: &Entity<BudgetCard>, cx: &mut Context<T>| {
        let status = state.read(cx).budgets().cloned();
        card.update(cx, |card, cx| card.set_status(status, cx));
    };
    read(&state, &card, cx);
    let follower = card.clone();
    cx.observe(&state, move |_, state, cx| read(&state, &follower, cx))
        .detach();
    cx.observe(&card, |_, _, cx| cx.notify()).detach();
    let state = state.downgrade();
    cx.subscribe(&card, move |_, card, Save(update), cx| {
        let engine = state
            .upgrade()
            .and_then(|state| state.read(cx).engine().cloned());
        let params = serde_json::json!(update);
        let card = card.downgrade();
        cx.spawn(async move |_, cx| {
            let result = match engine {
                Some(engine) => engine
                    .client()
                    .call(methods::BUDGETS_UPDATE, params)
                    .await
                    .map_err(|error| error.to_string())
                    .and_then(|value| {
                        serde_json::from_value::<BudgetStatus>(value).map_err(|e| e.to_string())
                    }),
                None => Err("This computer is still starting. Try again.".into()),
            };
            let _ = card.update(cx, |card, cx| card.saved(result, cx));
        })
        .detach();
    })
    .detach();
    card
}

/// General → Monthly budget. A shared workspace's is on Billing.
pub struct BudgetGroup(Entity<BudgetCard>);
impl BudgetGroup {
    pub fn new(state: &Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self(card(state, window, cx))
    }
    pub(super) fn shown(&self, cx: &gpui::App) -> bool {
        let status = self.0.read(cx).editable();
        status.is_some_and(|status| status.local)
    }
}
impl Render for BudgetGroup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let card = &self.0;
        let theme = Theme::of(cx).for_settings_surface();
        let (lines, error, dirty, saving) = card.update(cx, |card, cx| {
            (
                card.lines(cx),
                card.error().map(str::to_owned),
                card.dirty(cx),
                card.saving(),
            )
        });
        let mut rows = widgets::section_card(&theme).mt_0();
        for (index, line) in lines.into_iter().enumerate() {
            rows = rows.child(
                widgets::card_row(&theme, index == 0)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(widgets::row_title(&theme, line.title))
                            .child(widgets::meta_line(
                                &theme,
                                vec![div().child(line.description).into_any_element()],
                            )),
                    )
                    .child(line.control),
            );
        }
        let button = |id: &'static str, tone, label: &'static str| {
            widgets::text_action(&theme, tone, label)
                .id(id)
                .role(gpui::Role::Button)
                .aria_label(label)
                .tab_index(0)
        };
        let (reset, save) = (card.clone(), card.clone());
        widgets::group(
            &theme,
            "Monthly budget",
            "Estimated spend on this computer. Resets on the first of each month.",
        )
        .child(rows)
        .when_some(error, |view, error| {
            view.child(widgets::error_strip(&theme, error))
        })
        .when(dirty, |view| {
            view.child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(6.))
                    .px(px(8.))
                    .pt(px(8.))
                    .pb(px(4.))
                    .child(
                        button("budget-reset", widgets::ActionTone::Quiet, "Reset")
                            .on_click(move |_, _, cx| reset.update(cx, |card, cx| card.reset(cx))),
                    )
                    .child(
                        button("budget-save", widgets::ActionTone::Solid, "Save")
                            .when(saving, |b| b.opacity(0.5))
                            .on_click(move |_, _, cx| save.update(cx, |card, cx| card.save(cx))),
                    ),
            )
        })
    }
}
