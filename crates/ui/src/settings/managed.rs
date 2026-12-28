//! What an administrator set for this computer, as Settings shows it: a lock
//! beside each control it holds, and one card in General that says who set
//! it, where it was read from and what is wrong with it.
use super::widgets;
use crate::{icons, localization::message as tr, theme::Theme};
use gpui::{prelude::*, *};
use zuse_i18n::messages::policy as m;
use zuse_protocol::managed_policy::{ManagedPolicy, PolicyState};

/// "Managed by your organization", for beside a control that is locked.
pub(crate) fn lock(theme: &Theme, cx: &App) -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(4.))
        .text_size(crate::typography::text_xs())
        .text_color(theme.text_muted)
        .child(
            icons::icon(icons::ACCESS_ASK)
                .flex_none()
                .size(px(12.))
                .text_color(theme.text_muted),
        )
        .child(tr(cx, m::managed))
}

/// Who decides, in a sentence. Nothing on a computer without a policy.
pub(super) fn summary(policy: &ManagedPolicy, cx: &App) -> Option<String> {
    match (policy.state, &policy.organization) {
        (PolicyState::None, _) => None,
        (PolicyState::Refused, _) => Some(tr(cx, m::refused)),
        (PolicyState::Applied, Some(name)) => Some(tr(cx, |l| m::applied(l, name.as_str()))),
        (PolicyState::Applied, None) => Some(tr(cx, m::applied_unnamed)),
    }
}

/// The General card. Nothing on a computer without a policy.
pub(super) fn card(policy: &ManagedPolicy, theme: &Theme, cx: &App) -> Option<Div> {
    let summary = summary(policy, cx)?;
    let problems = policy.problems.iter().map(|problem| {
        let text = match &problem.rule {
            Some(rule) => format!("{rule}: {}", problem.message),
            None => problem.message.clone(),
        };
        widgets::inline_warning(theme, text)
    });
    let card = widgets::section_card(theme)
        .mt_0()
        .child(widgets::card_row(theme, true).child(widgets::row_copy(
            theme,
            &summary,
            &tr(cx, |l| m::read_from(l, policy.source.as_str())),
        )));
    Some(
        widgets::group(theme, tr(cx, m::managed), "")
            .child(card.when(!policy.problems.is_empty(), |card| {
                card.child(
                    div()
                        .px(px(11.))
                        .pb(px(12.))
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .children(problems),
                )
            }))
            .debug_selector(|| "managed-policy-card".into()),
    )
}
