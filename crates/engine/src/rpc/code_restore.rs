//! Restoring a chat's files to one of its replies: who may, when, and what
//! the transcript and the agents of the folder are told.
use super::*;
use crate::repos::CheckoutIdentity;
use zuse_protocol::code_restore::{
    CodeRestoreStatus, CodeRestoreTarget, RestoreChange, RestoreCodeRequest, RestoreFile,
    RestoredCode,
};

const RUNNING: &str = "Wait for the agent to finish, then try again.";
const BACKGROUND: &str = "The agent still has work running in the background. Stop it first.";
/// Paths named to the agent; past this it is told how many more there are.
const NOTE_PATHS: usize = 60;

fn failed(error: crate::EngineError) -> RpcError {
    RpcError::Failed(error.to_string())
}

impl EngineRpc {
    pub(super) async fn code_restore(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        // Own task: a started restore finishes even if its caller goes away,
        // and the git futures stay off the dispatcher's stack.
        let this = self.clone();
        let method = method.to_owned();
        tokio::spawn(async move {
            if method == methods::RESTORE_CODE {
                let request: RestoreCodeRequest = parse_params(params)?;
                return RpcReply::value(&this.restore_code(request).await?);
            }
            let target: CodeRestoreTarget = parse_params(params)?;
            if method == methods::PREVIEW_CODE_RESTORE {
                let identity = this.restorable_checkout(&target.chat_id).await?;
                this.require_idle_folder(&target.chat_id, &identity).await?;
                let preview = this
                    .diff_sync
                    .preview_restore(&target.chat_id, &identity, &target.message_id)
                    .await
                    .map_err(failed)?;
                return RpcReply::value(&preview);
            }
            let check = async {
                let identity = this.restorable_checkout(&target.chat_id).await?;
                this.diff_sync
                    .check_restore(&target.chat_id, &identity, &target.message_id)
                    .await
                    .map_err(failed)?;
                this.require_idle_folder(&target.chat_id, &identity).await?;
                Ok::<_, RpcError>(())
            };
            let unavailable = match check.await {
                Ok(()) => None,
                Err(RpcError::Failed(reason)) => Some(reason),
                Err(other) => return Err(other),
            };
            RpcReply::value(&CodeRestoreStatus { unavailable })
        })
        .await
        .map_err(|error| RpcError::Failed(format!("Restoring was interrupted: {error}")))?
    }

    async fn restorable_checkout(&self, chat_id: &str) -> Result<CheckoutIdentity, RpcError> {
        let refuse = |reason: &str| Err(RpcError::Failed(reason.into()));
        let Some(chat) = self.workspace.chat(chat_id).map_err(failed)? else {
            return refuse("This chat no longer exists.");
        };
        if chat.device_id != self.doc_host.device_id() {
            return refuse("This chat's files are on another computer.");
        }
        if chat.archived {
            return refuse("Unarchive this chat first.");
        }
        let cwd = crate::repos::map_chat_cwd(
            chat.cwd.as_deref().unwrap_or_default(),
            &self.repos.scratch_root(),
        )
        .map_err(RpcError::Failed)?;
        match self
            .repos
            .checkout_identity(std::path::Path::new(&cwd))
            .await
        {
            Ok(identity) => Ok(identity),
            Err(_) => refuse("This chat's folder is not a Git repository."),
        }
    }

    /// This computer's active chats that work in the checkout.
    async fn chats_in_checkout(
        &self,
        identity: &CheckoutIdentity,
    ) -> Result<Vec<zuse_protocol::Chat>, RpcError> {
        let mut found = Vec::new();
        for chat in self.workspace.read_chats().map_err(failed)? {
            if chat.device_id != self.doc_host.device_id() || chat.archived {
                continue;
            }
            let here = if chat.checkout_id.as_deref() == Some(identity.id.as_str()) {
                true
            } else if let Some(cwd) = chat.cwd.as_deref() {
                match crate::repos::map_chat_cwd(cwd, &self.repos.scratch_root()) {
                    Ok(cwd) => self
                        .repos
                        .checkout_identity(std::path::Path::new(&cwd))
                        .await
                        .is_ok_and(|other| other.id == identity.id),
                    Err(_) => false,
                }
            } else {
                false
            };
            if here {
                found.push(chat);
            }
        }
        Ok(found)
    }

    fn require_idle(&self, chat_id: &str, chats: &[zuse_protocol::Chat]) -> Result<(), RpcError> {
        let busy = |id: &str| self.sessions.works_in_folder(id);
        if busy(chat_id) {
            let turn = self.sessions.turn_in_flight(chat_id);
            let background = !turn && self.sessions.holds_background_work(chat_id);
            let reason = if background { BACKGROUND } else { RUNNING };
            return Err(RpcError::Failed(reason.into()));
        }
        match chats.iter().find(|chat| busy(&chat.id)) {
            Some(chat) => {
                let title = chat
                    .title
                    .as_deref()
                    .filter(|title| !title.trim().is_empty())
                    .unwrap_or("Another chat");
                Err(RpcError::Failed(handoff::same_folder(title)))
            }
            None => Ok(()),
        }
    }

    async fn require_idle_folder(
        &self,
        chat_id: &str,
        identity: &CheckoutIdentity,
    ) -> Result<(), RpcError> {
        self.require_idle(chat_id, &self.chats_in_checkout(identity).await?)
    }

    async fn restore_code(&self, request: RestoreCodeRequest) -> Result<RestoredCode, RpcError> {
        let RestoreCodeRequest {
            chat_id,
            message_id,
            expected,
        } = request;
        let identity = self.restorable_checkout(&chat_id).await?;
        let chats = self.chats_in_checkout(&identity).await?;
        // Checked and fenced under the computer-wide lock, so no turn, Git
        // action or archive slips in between. Turns sent now wait.
        let exclusive = self.sessions.archive_exclusive().await;
        self.require_idle(&chat_id, &chats)?;
        let _fence = self.sessions.fence_for_handoff(
            chats
                .iter()
                .map(|chat| chat.id.clone())
                .chain([chat_id.clone()]),
        );
        drop(exclusive);

        let handle = self.doc_host.open(&chat_id).map_err(failed)?;
        let message_at = handle
            .doc()
            .read_entries()
            .map_err(|e| RpcError::Failed(e.to_string()))?
            .iter()
            .find(|entry| entry.id == message_id)
            .map(|entry| entry.created_at)
            .ok_or_else(|| RpcError::Failed("This message no longer exists.".into()))?;
        let marker_id = format!("code-restored:{}", uuid::Uuid::new_v4());
        let (restored, files) = self
            .diff_sync
            .restore_code(
                &chat_id,
                &identity,
                &message_id,
                message_at,
                &expected,
                &marker_id,
            )
            .await
            .map_err(failed)?;

        // Its own entry (system role, complete), like a fork's seam.
        handle
            .doc()
            .push_message(&zuse_doc::SessionMessageEntry {
                duration_ms: None,
                id: marker_id.clone(),
                role: zuse_doc::MessageRole::System,
                parts: vec![zuse_doc::MessagePart::CodeRestored {
                    id: marker_id,
                    message_id: restored.message_id.clone(),
                    message_at: restored.message_at,
                    undone: restored.undone,
                }],
                created_at: chrono::Utc::now().timestamp_millis(),
                device_id: self.doc_host.device_id().to_owned(),
                status: Some(zuse_doc::MessageStatus::Complete),
                continuation_of: None,
            })
            .map_err(|e| RpcError::Failed(e.to_string()))?;
        if let Some(runtime) = &self.chat_runtime {
            for chat in &chats {
                let own = chat.id == chat_id;
                runtime.note_for_next_turn(&chat.id, note(&restored, &files, own));
            }
        }
        Ok(restored)
    }
}

/// What an agent working in the folder reads before its next prompt.
fn note(restored: &RestoredCode, files: &[RestoreFile], own: bool) -> String {
    let when = chrono::DateTime::from_timestamp_millis(restored.message_at)
        .map(|at| at.format("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_default();
    let mut text = match (restored.undone, own) {
        (false, true) => format!(
            "The user restored the files in this folder to how they were after your reply from {when}. Changes made after it are gone from the files."
        ),
        (true, true) => format!(
            "The user undid restoring the files in this folder to your reply from {when}. The changes made after that reply are back."
        ),
        (_, false) => "The user restored files in this folder to an earlier state.".to_owned(),
    };
    text.push_str(
        " Commits and the branch did not change. Read these files again before relying on what you remember of them:",
    );
    for file in files.iter().take(NOTE_PATHS) {
        let change = match file.change {
            RestoreChange::Restored => "changed",
            RestoreChange::Removed => "deleted",
            RestoreChange::BroughtBack => "created",
        };
        text.push_str(&format!("\n- {} ({change})", file.path));
    }
    if files.len() > NOTE_PATHS {
        text.push_str(&format!("\n- and {} more", files.len() - NOTE_PATHS));
    }
    text
}
