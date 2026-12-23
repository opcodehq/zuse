//! A cloud conversation's messages, over the three message calls
//! ([`zuse_protocol::messages`]). Not built yet: the tests beside this file
//! say what it has to do.
use super::*;

/// The clock of everything here: resend delays, attempt timeouts, the poll.
pub(crate) const TICK: std::time::Duration = std::time::Duration::from_millis(500);

pub(crate) fn is_message_call(method: &str) -> bool {
    matches!(
        method,
        methods::SUBMIT_MESSAGE | methods::ACT_ON_MESSAGE | methods::READ_MESSAGES
    )
}

impl WorkspaceView {
    pub(crate) fn read_cloud_messages(&mut self, _cx: &mut Context<Self>) {}
    pub(crate) fn retry_cloud_message(&mut self, _message: &str, _cx: &mut Context<Self>) {}
    pub(crate) fn dismiss_cloud_message(&mut self, _message: &str, _cx: &mut Context<Self>) {}
    pub(crate) fn clear_cloud_record_overlay(&mut self) {}
    pub(crate) fn show_cloud_records(&mut self) {}
}

#[cfg(test)]
mod tests;
