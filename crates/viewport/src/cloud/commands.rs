//! API command availability is separate from a live execution connection.
//!
//! Two questions, asked apart: is the open chat a cloud conversation (its
//! queue, activity and pending messages are the server's records, for
//! everybody), and may this viewer send to it and act on its messages.
use super::*;

pub(crate) const READ_ONLY: &str = "You can read this conversation, but not send to it.";

impl WorkspaceView {
    /// The open chat is a conversation on a cloud computer. Whatever the
    /// viewer may do, its messages are read from the server's records and
    /// none of a paired device's queue calls is ever made for it.
    pub(crate) fn cloud_conversation(&self) -> bool {
        self.cloud.guest
    }
    /// The server has said this viewer may only read the cloud conversation.
    /// Nothing they press asks for its computer: somebody who cannot send
    /// never wakes one. Until the server has said what they may do, nothing
    /// is assumed, and the server refuses whoever may not.
    pub(crate) fn cloud_read_only(&self) -> bool {
        self.cloud_conversation() && self.cloud.guest_status["taskCommandCanEdit"] == false
    }
    /// This viewer may send to the cloud conversation and act on its
    /// messages. Somebody who may not still reads everything.
    pub(crate) fn cloud_server_commands(&self) -> bool {
        self.cloud_conversation()
            && self.cloud.guest_status["commandDeliveryMode"] == "server-admitted-v2"
            && self.cloud.guest_status["commandAdmissionVersion"] == 2
            && self.cloud.guest_status["commandApiAuthorized"] == true
            && self.cloud.guest_status["taskCommandCanEdit"] == true
            && !self.cached_only
    }
    pub(crate) fn cloud_command_cwd(&self) -> String {
        let cwd = self.cwd();
        if self.cloud.guest
            && self.cloud.guest_status["commandDeliveryMode"] == "server-admitted-v2"
            && self.selected.as_ref().and_then(|c| c["cwd"].as_str()) == Some(cwd.as_str())
        {
            ".".into()
        } else {
            cwd
        }
    }
    pub(crate) fn selected_cloud_run_selection(
        &self,
    ) -> Option<zuse_protocol::cloud_task_commands::RunSelection> {
        let chat = self.selected.as_ref()?;
        if self.model_dirty
            || self.model_save.is_some()
            || self.access_change_pending_for_selection()
            || chat["id"]
                .as_str()
                .is_some_and(|id| self.model_unconfirmed.contains(id))
        {
            return None;
        }
        if self.cloud.cached {
            // Authenticated history owns the disconnected default. A local
            // provider catalog or an unconfirmed picker cannot replace it.
            let (workspace, session, saved) = self.cloud.cached_run_selection.as_ref()?;
            if self.cloud.guest_workspace.as_deref() != Some(workspace.as_str())
                || chat["id"].as_str() != Some(session.as_str())
            {
                return None;
            }
            let target_confirmed = self.model_confirmed
                && self.model_host.confirmed
                && self.model_host.target.as_deref() == chat["deviceId"].as_str();
            if !target_confirmed {
                return Some(saved.clone());
            }
        }
        if self.model_change_pending_for_selection() {
            return None;
        }
        let provider = self.composer_provider()?;
        if provider["installed"] == false {
            return None;
        }
        let model = self.model.as_ref().filter(|m| !m.trim().is_empty())?;
        serde_json::from_value(json!({"harness":provider["id"],"model":model,"reasoning":self.reasoning,"modelOptions":self.model_options,"sandbox":self.sandbox})).ok()
    }
}
