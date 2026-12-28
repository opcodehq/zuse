//! Offers to compact the open chat when it is long and its agent no longer
//! has it cached. The chat's engine decides; this shows it beside Send.
use gpui::{Context, Role, Task, div, prelude::*, px};
use zuse_i18n::messages as msg;
use zuse_protocol::compact_idle::CompactIdleOffer;
use zuse_rpc::{ChatConfigTarget, methods};

use super::{Composer, SEND_BUTTON_RADIUS, SEND_BUTTON_SIZE, SendButtonMode};
use crate::localization::message as tr;
use crate::state::EngineHandle;
use crate::theme::Theme;
use crate::tooltip::TooltipExt as _;

/// The open chat's offer, followed for as long as it stays open.
pub(super) struct Watched {
    chat: ChatConfigTarget,
    engine: EngineHandle,
    offered: bool,
    _task: Task<()>,
}

impl Composer {
    /// The Compact key, while the open chat's engine offers it.
    pub(super) fn render_compact_key(
        &mut self,
        mode: SendButtonMode,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        self.follow_compact_offer(cx);
        if mode != SendButtonMode::Send || !self.compact_offer.as_ref()?.offered {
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

    fn follow_compact_offer(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        // A cloud computer would have to wake up to answer.
        let open = (!self.side_chat && !self.native_cloud_task())
            .then(|| Some((state.selected_chat_row()?, state.engine()?.clone())))
            .flatten()
            .filter(|(chat, engine)| {
                engine.cloud_target().is_none()
                    && !chat.device_id.starts_with(crate::computers::CLOUD_PREFIX)
            })
            .map(|(chat, engine)| {
                let chat = ChatConfigTarget {
                    chat_id: chat.id.clone(),
                    device_id: chat.device_id.clone(),
                };
                (chat, engine)
            });
        let Some((chat, engine)) = open else {
            self.compact_offer = None;
            return;
        };
        if self
            .compact_offer
            .as_ref()
            .is_some_and(|now| now.chat == chat && now.engine.same_connection(&engine))
        {
            return;
        }
        let connection = engine.clone();
        let params = chat.params();
        let task = cx.spawn(async move |this, cx| {
            // An engine that predates this answers with an error.
            let Ok(mut offers) = connection
                .client()
                .subscribe_checked(methods::WATCH_COMPACT_IDLE_OFFER, params)
                .await
            else {
                return;
            };
            loop {
                let next = offers.recv().await;
                let ended = next.is_none();
                let offer = next
                    .and_then(|value| serde_json::from_value::<CompactIdleOffer>(value).ok())
                    .unwrap_or_default();
                let alive = this.update(cx, |this, cx| {
                    if let Some(watched) = &mut this.compact_offer
                        && watched.offered != offer.offered
                    {
                        watched.offered = offer.offered;
                        cx.notify();
                    }
                });
                if ended || alive.is_err() {
                    return;
                }
            }
        });
        self.compact_offer = Some(Watched {
            chat,
            engine,
            offered: false,
            _task: task,
        });
    }
}
