//! Offers to compact the open chat when it is long and its agent no longer
//! has it cached. The chat's computer decides; this shows it with the context
//! ring, which says how long the chat is.
use gpui::{Context, Role, div, prelude::*, px};
use zuse_i18n::messages as msg;

use super::{ACTION_PRIMARY_GAP, Composer, SendButtonMode};
use crate::localization::message as tr;
use crate::theme::Theme;
use crate::tooltip::TooltipExt as _;

/// As tall as the ring's own key and the model pill beside it.
const HEIGHT: f32 = 28.0;

impl Composer {
    /// The context ring, joined into one pill with the Compact key while the
    /// open chat's engine offers it.
    pub(super) fn render_context_ring(
        &self,
        mode: SendButtonMode,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let ring = self.account_usage.clone();
        let offered = !self.side_chat && self.state.read(cx).compact_offered();
        if mode != SendButtonMode::Send || !offered {
            return ring.into_any_element();
        }
        let blocked = self.send_blocked(cx);
        let tokens = self
            .state
            .read(cx)
            .context_usage
            .and_then(|usage| usage.tokens);
        let theme = Theme::of(cx);
        let key = div()
            .id("composer-compact")
            .debug_selector(|| "composer-compact".into())
            .role(Role::Button)
            .h_full()
            // The ring keeps a gap to what follows it.
            .ml(px(-ACTION_PRIMARY_GAP))
            .pl(px(4.0))
            .pr(px(12.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .rounded_r_full()
            .text_size(crate::typography::text_xs())
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.text)
            .child(tr(cx, msg::native::compact_offer))
            .children(tokens.map(|tokens| {
                div()
                    .text_color(theme.text_muted.opacity(0.7))
                    .child(crate::context_usage::format_tokens(tokens))
            }))
            .tip(tr(cx, msg::native::compact_offer_detail))
            .when(blocked, |key| key.opacity(0.5))
            .when(!blocked, |key| {
                key.cursor_pointer()
                    .tab_index(0)
                    .focus_visible(|style| style.border_1().border_color(theme.accent))
                    .hover(|style| style.bg(theme.muted_fill()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.send_reply("/compact".into(), cx);
                    }))
            });
        div()
            .h(px(HEIGHT))
            .mr(px(ACTION_PRIMARY_GAP))
            .pl(px(2.0))
            .flex()
            .items_center()
            .rounded_full()
            .bg(theme.muted_fill().opacity(0.65))
            .child(ring)
            .child(key)
            .into_any_element()
    }
}
