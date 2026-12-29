//! Offers to compact the open chat when it is long and its agent no longer
//! has it cached. The chat's computer decides; here the context ring grows
//! into a pill, and its card asks before anything is sent.
use gpui::{Context, Role, div, prelude::*, px};
use zuse_i18n::messages as msg;

use super::AccountUsage;
use crate::context_usage;
use crate::localization::message as tr;
use crate::popover;
use crate::theme::Theme;

/// As tall as the model pill beside it.
const PILL_HEIGHT: f32 = 28.0;

/// The person confirmed: send `/compact` to the open chat.
pub(crate) struct CompactChat;

impl gpui::EventEmitter<CompactChat> for AccountUsage {}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct CompactOffer {
    /// The composer can't send right now.
    pub blocked: bool,
}

impl AccountUsage {
    pub(crate) fn offer_compact(&mut self, offer: Option<CompactOffer>, cx: &mut Context<Self>) {
        if self.compact != offer {
            self.compact = offer;
            cx.notify();
        }
    }

    /// The ring as a pill: how full the chat is, and what helps.
    pub(super) fn compact_pill(
        &self,
        fraction: Option<f32>,
        high: bool,
        open: bool,
        theme: &Theme,
        cx: &Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let tokens = self
            .state
            .read(cx)
            .context_usage
            .and_then(|usage| usage.tokens);
        let fill = theme.muted_fill();
        div()
            .id("composer-compact")
            .debug_selector(|| "composer-compact".into())
            .role(Role::Button)
            .tab_index(0)
            .focus_visible(|style| style.border_1().border_color(theme.accent))
            .flex_none()
            .h(px(PILL_HEIGHT))
            .pl(px(8.0))
            .pr(px(12.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .rounded_full()
            .cursor_pointer()
            .bg(if open { fill } else { fill.opacity(0.65) })
            .hover(|style| style.bg(fill))
            .text_size(crate::typography::text_xs())
            .child(context_usage::ring(fraction, high, theme))
            .child(
                // Not on the pill: its card would inherit it.
                div()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(tr(cx, msg::native::compact_offer)),
            )
            .children(tokens.map(|tokens| {
                div()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text_muted.opacity(0.7))
                    .child(context_usage::format_tokens(tokens))
            }))
    }

    /// The card's last section: what compacting does, and the key that does it.
    pub(super) fn compact_section(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let CompactOffer { blocked } = self.compact?;
        let label = tr(cx, msg::native::compact_offer);
        let key = popover::btn_primary(theme, &label)
            .id("composer-compact-confirm")
            .debug_selector(|| "composer-compact-confirm".into())
            .role(Role::Button)
            .aria_label(label)
            .mt(px(4.0))
            .h(px(PILL_HEIGHT))
            .py(px(0.0))
            .flex()
            .items_center()
            .justify_center()
            .text_size(crate::typography::text_xs())
            .when(blocked, |key| key.opacity(0.5))
            .when(!blocked, |key| {
                key.tab_index(0)
                    .focus_visible(|style| style.border_1().border_color(theme.accent))
                    .on_click(cx.listener(|usage, _, _, cx| {
                        usage.dismiss(cx);
                        cx.emit(CompactChat);
                    }))
            });
        Some(
            context_usage::section(theme)
                .child(
                    div()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(tr(cx, msg::native::compact_confirm)),
                )
                .child(
                    div()
                        .text_color(theme.text_muted)
                        .child(tr(cx, msg::native::compact_confirm_detail)),
                )
                .child(key),
        )
    }
}
