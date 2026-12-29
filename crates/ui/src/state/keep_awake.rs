//! Whether this state's computer is kept awake, and how that reads.
use gpui::App;
use zuse_i18n::messages::native as msg;
use zuse_protocol::keep_awake::{
    KeepAwakeStatus, KeepAwakeUnavailable, KeepAwakeWhen, SetKeepAwakeRequest,
};

use super::AppState;
use crate::localization::message as tr;

impl AppState {
    /// `None` until the engine says, and for good from a cloud computer or an
    /// engine from before the setting.
    pub(crate) fn keep_awake(&self) -> Option<&KeepAwakeStatus> {
        self.keep_awake.as_ref()
    }

    pub(crate) fn apply_keep_awake(&mut self, status: KeepAwakeStatus) -> bool {
        let next = Some(status);
        let changed = self.keep_awake != next;
        self.keep_awake = next;
        changed
    }

    /// Save the choice on the computer. Its watch brings it back. `None` while
    /// the computer is not connected.
    pub(crate) fn choose_keep_awake(
        &self,
        when: KeepAwakeWhen,
    ) -> Option<impl Future<Output = Result<(), String>> + use<>> {
        let engine = self.engine()?.clone();
        Some(async move {
            let params = serde_json::to_value(SetKeepAwakeRequest { when }).unwrap_or_default();
            engine
                .client()
                .call(zuse_rpc::methods::SET_KEEP_AWAKE, params)
                .await
                .map(drop)
                .map_err(|error| error.to_string())
        })
    }

    /// What keeps the computer awake now, naming the chat when it is one.
    pub(crate) fn kept_awake_for(&self, cx: &App) -> Option<String> {
        let status = self.keep_awake.as_ref().filter(|status| status.awake())?;
        Some(match status.chats.as_slice() {
            [] => tr(cx, msg::keep_awake_elsewhere),
            [only] => {
                let title = self
                    .chats
                    .iter()
                    .find(|chat| chat.id == *only)
                    .and_then(|chat| chat.title.clone());
                match title {
                    Some(title) => tr(cx, |l| msg::keep_awake_for_chat(l, title)),
                    None => tr(cx, |l| msg::keep_awake_for_chats_plural(l, 1)),
                }
            }
            chats => tr(cx, |l| {
                msg::keep_awake_for_chats_plural(l, chats.len() as i64)
            }),
        })
    }

    /// Why the setting does not do what it says at the moment, or what it
    /// does.
    pub(crate) fn keep_awake_now(&self, cx: &App) -> Option<String> {
        let status = self.keep_awake.as_ref()?;
        match status.unavailable {
            Some(KeepAwakeUnavailable::NoLoginSession) => {
                Some(tr(cx, msg::keep_awake_no_login_session))
            }
            Some(KeepAwakeUnavailable::Unsupported) => Some(tr(cx, msg::keep_awake_unsupported)),
            None if status.on_battery => Some(tr(cx, msg::keep_awake_on_battery)),
            None => self.kept_awake_for(cx),
        }
    }
}
