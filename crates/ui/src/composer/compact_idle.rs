//! Offers to compact the open chat when it is long and its agent no longer
//! has it cached. The chat's computer decides; this shows it beside Send.
use gpui::{Context, Role, div, prelude::*, px};
use zuse_i18n::messages as msg;

use super::{Composer, SEND_BUTTON_RADIUS, SEND_BUTTON_SIZE, SendButtonMode};
use crate::localization::message as tr;
use crate::theme::Theme;
use crate::tooltip::TooltipExt as _;

impl Composer {
    /// The Compact key, while the open chat's engine offers it.
    pub(super) fn render_compact_key(
        &self,
        mode: SendButtonMode,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let offered = !self.side_chat && self.state.read(cx).compact_offered();
        if mode != SendButtonMode::Send || !offered {
            return None;
        }
        let blocked = self.send_blocked(cx);
        let theme = Theme::of(cx);
        Some(
            div()
                .id("composer-compact")
                .debug_selector(|| "composer-compact".into())
                .role(Role::Button)
                .h(px(SEND_BUTTON_SIZE))
                .px(px(10.0))
                .mr(px(6.0))
                .flex()
                .flex_none()
                .items_center()
                .rounded(px(SEND_BUTTON_RADIUS))
                .bg(theme.muted_fill().opacity(0.65))
                .text_size(px(12.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text)
                .child(tr(cx, msg::native::compact_offer))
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
                })
                .into_any_element(),
        )
    }
}
