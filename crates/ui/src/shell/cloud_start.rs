//! Cloud-only projects use the current native new-conversation canvas.
use super::*;
impl Shell {
    pub(super) fn open_new_cloud_session(
        &mut self,
        project: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        self.open_new_cloud_session_in(project, None, cx);
    }

    /// A new chat on Cloud with `project`, keeping `local_space` (the same
    /// repository's checkout here) selected so Local and Worktree stay one
    /// pick away in the workspace menu.
    pub(super) fn open_new_cloud_session_in(
        &mut self,
        project: serde_json::Value,
        local_space: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.state.read(cx).cloud_access().withholds_cloud() {
            self.open_settings(SettingsSection::Billing, cx);
            return;
        }
        let project = self
            .state
            .read(cx)
            .cloud_sidebar_projects(cx)
            .into_iter()
            .find(|row| {
                row["projectId"] == project["projectId"] && row["accountId"] == project["accountId"]
            });
        let Some(project) = project else {
            self.open_settings(SettingsSection::Devices, cx);
            return;
        };
        self.start_cloud_canvas(project, local_space, cx);
    }

    /// The new-chat canvas with Cloud as its destination on `project`. New
    /// cloud chats are for Cloud subscribers; anyone else lands on Billing
    /// (or General when signed out) to subscribe first. Returns whether the
    /// canvas opened.
    pub(super) fn start_cloud_canvas(
        &mut self,
        project: serde_json::Value,
        local_space: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.state.read(cx).cloud_access().withholds_cloud() {
            self.open_settings(SettingsSection::Billing, cx);
            return false;
        }
        self.sync_cloud_tab_scope(cx);
        if !self.cloud_tab_navigation_ready(cx) {
            return false;
        }
        // The canvas in front keeps its choices before its project changes.
        self.track_current_cloud_canvas(cx);
        self.state
            .update(cx, |state, _| state.cloud_project = Some(project.clone()));
        // Cloud is a destination of the native composer, not another window.
        // Bypass open_new_session's cloud-only dispatch to avoid recursion.
        self.reset_new_session_canvas(local_space, cx);
        true
    }

    /// A new chat beside the cloud chat it was asked from, on a model of the
    /// member's own account that chat's computer cannot run.
    pub(super) fn open_new_chat_on_account(
        &mut self,
        chat: crate::pickers::NewChatOnAccount,
        cx: &mut Context<Self>,
    ) {
        let project = self
            .state
            .read(cx)
            .cloud_sidebar_workspace_project(&chat.workspace, cx)
            .filter(|project| project["canCreate"] != false)
            .cloned();
        let Some(project) = project else {
            crate::toast::error(cx, "This chat's project can't start new chats.");
            return;
        };
        if !self.start_cloud_canvas(project, None, cx) {
            return;
        }
        let pickers = self.with_chat(cx, |surface, cx| {
            surface.chat.composer().read(cx).pickers().clone()
        });
        pickers.update(cx, |pickers, cx| pickers.start_on_account(&chat, cx));
    }
}
