//! Which review loop the composer shows, and handing a new chat its choice.
use super::*;
use crate::review_loop::{ReviewLoopControl, Scope};
use zuse_protocol::capabilities::REVIEW_LOOP_V1;
use zuse_protocol::review_loop::ReviewLoopSettings;

impl Composer {
    /// The chat (or canvas) the loop's control is for, and its computer.
    fn review_scope(&self, cx: &App) -> Option<(Scope, Option<String>)> {
        if self.side_chat || self.cached_cloud() || self.cloud_launch_pending(cx) {
            return None;
        }
        let state = self.state.read(cx);
        if state.selected_chat_is_intern_coordinator() {
            return None;
        }
        let (scope, device) = match &state.selected_chat {
            Some(_) => {
                let chat = state.selected_chat_row()?;
                (Scope::Chat(chat.id.clone()), Some(chat.device_id.clone()))
            }
            None => {
                state.selected_space_row()?;
                (Scope::Draft, state.effective_device_id())
            }
        };
        let device = device.or_else(|| state.local_device_id.clone())?;
        state.device_supports(&device, REVIEW_LOOP_V1).then(|| {
            let remote = state.local_device_id.as_deref() != Some(device.as_str());
            (scope, remote.then_some(device))
        })
    }

    pub(super) fn sync_review_loop(&mut self, cx: &mut Context<Self>) {
        let Some((scope, target)) = self.review_scope(cx) else {
            self.review_loop = None;
            return;
        };
        if self
            .review_loop
            .as_ref()
            .is_some_and(|control| control.read(cx).is_for(&scope, &target))
        {
            return;
        }
        let state = self.state.clone();
        let input = self.input.focus_handle(cx);
        let control = cx.new(|cx| {
            let mut control = ReviewLoopControl::new(state, scope, target, cx);
            control.return_focus = Some(input);
            control
        });
        cx.observe(&control, |_, _, cx| cx.notify()).detach();
        self.review_loop = Some(control);
    }

    /// A new chat still following the default shows the current one.
    pub(crate) fn refresh_review_default(&mut self, cx: &mut Context<Self>) {
        if let Some(control) = &self.review_loop {
            control.update(cx, |control, cx| {
                if control.follows_default() {
                    control.refresh(cx);
                }
            });
        }
    }

    /// Whether the add menu's item is checked, and whether it can be used.
    pub(super) fn review_loop_item(&self, cx: &App) -> (bool, bool) {
        self.review_loop.as_ref().map_or((false, false), |control| {
            let control = control.read(cx);
            (
                control.enabled(),
                control.enabled() || !control.unavailable(),
            )
        })
    }

    /// Why the add menu's item is disabled.
    pub(super) fn review_loop_reason(&self, cx: &App) -> Option<SharedString> {
        if let Some(control) = &self.review_loop {
            return control.read(cx).reason();
        }
        let state = self.state.read(cx);
        let reason = if self.cached_cloud() || self.cloud_launch_pending(cx) {
            tr(cx, msg::native::review_loop_needs_local)
        } else if state.selected_chat.is_none() && state.selected_space_row().is_none() {
            tr(cx, msg::native::review_loop_needs_git)
        } else if self.side_chat || state.selected_chat_is_intern_coordinator() {
            tr(cx, msg::native::review_loop_needs_chat)
        } else {
            tr(cx, msg::native::review_loop_needs_update)
        };
        Some(reason.into())
    }

    pub(super) fn toggle_review_loop(&mut self, cx: &mut Context<Self>) {
        if let Some(control) = &self.review_loop {
            control.update(cx, |control, cx| {
                control.set_enabled(!control.enabled(), cx);
            });
        }
    }

    pub(super) fn take_review_draft(&mut self, cx: &App) -> Option<ReviewLoopSettings> {
        self.review_loop.as_ref()?.read(cx).draft()
    }
}

/// Give a chat that was just created the canvas's choice. Without one the
/// engine applies the saved default itself.
pub(super) async fn apply_draft(
    engine: &crate::state::EngineHandle,
    chat_id: &str,
    target: &Option<String>,
    settings: ReviewLoopSettings,
    cx: &mut gpui::AsyncApp,
) {
    let mut params = serde_json::to_value(settings).unwrap_or_default();
    params["chatId"] = chat_id.into();
    params["targetDeviceId"] = target.clone().into();
    if let Err(error) = attachments::call_with_timeout(
        engine,
        cx.background_executor(),
        methods::SET_REVIEW_LOOP,
        params,
        std::time::Duration::from_secs(30),
    )
    .await
    {
        tracing::warn!(%error, "couldn't turn on the review loop for a new chat");
    }
}
