//! API command availability is separate from a live execution connection.
use super::*;
impl WorkspaceView {
    pub(crate) fn cloud_unreviewed_command(&self) -> Option<String> {
        if !self.cloud_server_commands() {
            return None;
        }
        let session = self.selected.as_ref()?["id"].as_str()?;
        self.cloud
            .command_admissions
            .iter()
            .find(|row| {
                row["sessionId"] == session
                    && row["executionState"] == "outcome-unknown"
                    && row["unknownReviewed"] != true
            })
            .and_then(|row| row["commandId"].as_str())
            .filter(|id| !id.is_empty() && id.len() <= 512)
            .map(str::to_owned)
    }
    pub(crate) fn review_unknown_command(&mut self, cx: &mut Context<Self>) {
        if self.unknown_review_request.is_some() {
            return;
        }
        let Some(target) = self.cloud_unreviewed_command() else {
            return;
        };
        let Some(session) = self
            .selected
            .as_ref()
            .and_then(|v| v["id"].as_str())
            .map(str::to_owned)
        else {
            return;
        };
        let request = json!({"commandId":uuid::Uuid::new_v4().to_string(),"sessionId":session,"action":{"type":"review-unknown","interruptedCommandId":target}});
        let id = self.call(methods::CLOUD_TASK_COMMAND, json!({"request":request}));
        self.unknown_review_request = Some((id, session, target));
        cx.notify();
    }
    pub(crate) fn receive_unknown_review(
        &mut self,
        id: u64,
        frame: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if self
            .unknown_review_request
            .as_ref()
            .is_none_or(|(pending, _, _)| *pending != id)
        {
            return false;
        }
        if frame.get("ok").is_none() && frame.get("err").is_none() && frame["done"] != true {
            return true;
        }
        let (_, session, target) = self.unknown_review_request.take().unwrap();
        self.pending.remove(&id);
        if self.selected.as_ref().and_then(|v| v["id"].as_str()) != Some(session.as_str()) {
            return true;
        }
        if frame["ok"]["reviewed"] == true && frame["ok"]["interruptedCommandId"] == target {
            if self.cloud.reviewed_commands.len() < 4096 {
                self.cloud
                    .reviewed_commands
                    .insert((session.clone(), target.clone()));
            }
            for row in &mut self.cloud.command_admissions {
                if row["sessionId"] == session && row["commandId"] == target {
                    row["unknownReviewed"] = json!(true);
                }
            }
            if let Some(chat) = self.selected.clone() {
                self.refresh_queue_snapshot(&chat, cx);
            }
        } else {
            self.error=Some("The recovery review was not confirmed. Check its current status before sending new work.".into());
        }
        cx.notify();
        true
    }
    /// The history read's rows, kept only to find an earlier action whose
    /// outcome is unknown and still needs the person's review.
    pub(crate) fn keep_cloud_admissions(&mut self, admissions: &[Value]) {
        for row in admissions.iter().filter(|v| v["unknownReviewed"] == true) {
            if self.cloud.reviewed_commands.len() < 4096
                && let Some((session, command)) =
                    row["sessionId"].as_str().zip(row["commandId"].as_str())
            {
                self.cloud
                    .reviewed_commands
                    .insert((session.to_owned(), command.to_owned()));
            }
        }
        self.cloud.command_admissions = admissions.to_vec();
        for row in &mut self.cloud.command_admissions {
            if row["sessionId"]
                .as_str()
                .zip(row["commandId"].as_str())
                .is_some_and(|(sid, cid)| {
                    self.cloud
                        .reviewed_commands
                        .contains(&(sid.to_owned(), cid.to_owned()))
                })
            {
                row["unknownReviewed"] = json!(true);
            }
        }
    }
    pub(crate) fn cloud_server_commands(&self) -> bool {
        self.cloud.guest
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

#[cfg(test)]
mod tests;
