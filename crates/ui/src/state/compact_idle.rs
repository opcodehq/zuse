//! Compacting long chats that sit idle, as this state's engine has it: the
//! choice, and whether the open chat is offered it now.
use std::time::Duration;

use gpui::{Context, Task};
use zuse_protocol::compact_idle::{CompactIdleOffer, CompactIdleSettings};
use zuse_rpc::{ChatConfigTarget, methods};

use super::{AppState, EngineHandle};

/// An engine that predates the offer, or is away, is asked again this often.
const ASK_AGAIN: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(super) struct CompactIdle {
    settings: Option<CompactIdleSettings>,
    offered: bool,
    offer_watch: Option<Task<()>>,
}

impl AppState {
    /// `None` until the engine says, and for good from a cloud computer or an
    /// engine from before the setting.
    pub(crate) fn compact_idle(&self) -> Option<CompactIdleSettings> {
        self.compact_idle.settings
    }

    pub(super) fn apply_compact_idle(&mut self, settings: CompactIdleSettings) -> bool {
        self.compact_idle.settings.replace(settings) != Some(settings)
    }

    /// Whether to offer compacting the open chat. Its computer decides.
    pub(crate) fn compact_offered(&self) -> bool {
        self.compact_idle.offered
    }

    /// Follow the offer for the open chat, until the next one.
    pub(crate) fn follow_compact_offer(
        &mut self,
        open: Option<(ChatConfigTarget, EngineHandle)>,
        cx: &mut Context<Self>,
    ) {
        self.compact_idle.offered = false;
        self.compact_idle.offer_watch = open
            // A cloud computer would have to wake up to answer.
            .filter(|(chat, engine)| {
                engine.cloud_target().is_none()
                    && !chat.device_id.starts_with(crate::computers::CLOUD_PREFIX)
            })
            .map(|(chat, engine)| {
                cx.spawn(async move |this, cx| {
                    loop {
                        let offers = engine
                            .client()
                            .subscribe_checked(methods::WATCH_COMPACT_IDLE_OFFER, chat.params())
                            .await;
                        let mut offers = offers.ok();
                        loop {
                            let next = match &mut offers {
                                Some(offers) => offers.recv().await,
                                None => None,
                            };
                            let ended = next.is_none();
                            let offer: CompactIdleOffer = next
                                .and_then(|value| serde_json::from_value(value).ok())
                                .unwrap_or_default();
                            let alive = this.update(cx, |state, cx| {
                                if state.compact_idle.offered != offer.offered {
                                    state.compact_idle.offered = offer.offered;
                                    cx.notify();
                                }
                            });
                            if alive.is_err() {
                                return;
                            }
                            if ended {
                                break;
                            }
                        }
                        cx.background_executor().timer(ASK_AGAIN).await;
                    }
                })
            });
    }
}
