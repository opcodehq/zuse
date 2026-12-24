//! Restoring a chat's files to one of its replies: who may, when, and what
//! the transcript and the agents of the folder are told.
use super::*;
use crate::repos::CheckoutIdentity;
use zuse_protocol::code_restore::{
    CodeRestoreTarget, RestoreChange, RestoreCodeRequest, RestoreFile, RestoredCode,
};

const RUNNING: &str = "Wait for the agent to finish, then try again.";
const BACKGROUND: &str = "The agent still has work running in the background. Stop it first.";
/// Paths named to the agent; past this it is told how many more there are.
const NOTE_PATHS: usize = 60;
/// Characters of a message its restore row shows.
const TITLE_CHARS: usize = 60;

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
            let identity = this.restorable_checkout(&target.chat_id).await?;
            let chats = this.chats_in_checkout(&identity).await?;
            this.require_idle(&target.chat_id, &chats)?;
            let preview = this
                .diff_sync
                .preview_restore(&target.chat_id, &identity, &target.message_id)
                .await
                .map_err(failed)?;
            RpcReply::value(&preview)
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
            let checkout = chat.checkout_id.as_deref().filter(|id| !id.is_empty());
            let here = match (checkout, chat.cwd.as_deref()) {
                (Some(checkout), _) => checkout == identity.id,
                // Not stamped yet: ask git at most once per folder.
                (None, Some(cwd)) => {
                    match crate::repos::map_chat_cwd(cwd, &self.repos.scratch_root()) {
                        Ok(cwd) => self
                            .diff_sync
                            .known_checkout(&cwd)
                            .await
                            .is_some_and(|other| other.id == identity.id),
                        Err(_) => false,
                    }
                }
                (None, None) => false,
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

    async fn restore_code(&self, request: RestoreCodeRequest) -> Result<RestoredCode, RpcError> {
        let RestoreCodeRequest {
            chat_id,
            message_id,
            expected,
        } = request;
        let identity = self.restorable_checkout(&chat_id).await?;
        let chats = self.chats_in_checkout(&identity).await?;
        // Checked and fenced under the computer-wide lock, so no turn, Git
        // action or archive slips in between. Until the files are written,
        // everything that changes this folder waits; other folders do not.
        let exclusive = self.sessions.archive_exclusive().await;
        self.require_idle(&chat_id, &chats)?;
        let ids = chats.iter().map(|chat| chat.id.clone());
        let _fence = self
            .sessions
            .fence_for_handoff(ids.chain([chat_id.clone()]))
            .with_folder(identity.root.clone());
        drop(exclusive);

        let handle = self.doc_host.open(&chat_id).map_err(failed)?;
        let entries = handle
            .doc()
            .read_entries()
            .map_err(|e| RpcError::Failed(e.to_string()))?;
        let marker_id = format!("code-restored:{}", uuid::Uuid::new_v4());
        let ids: Vec<String> = chats.iter().map(|chat| chat.id.clone()).collect();
        let show = |restored: &RestoredCode| self.show_code_restore(&handle, restored);
        let (restored, files) = self
            .diff_sync
            .restore_code(
                &chat_id,
                &ids,
                &identity,
                &message_id,
                title(&entries, &message_id),
                &expected,
                &marker_id,
                show,
            )
            .await
            .map_err(failed)?;
        if let Some(runtime) = &self.chat_runtime {
            for chat in &chats {
                let own = chat.id == chat_id;
                runtime.note_for_next_turn(&chat.id, note(&restored, &files, own));
            }
        }
        Ok(restored)
    }

    /// Write the restore's transcript row (system role, complete, like a
    /// fork's seam), or bring the one it already has up to date.
    fn show_code_restore(
        &self,
        handle: &crate::doc_host::ChatDocHandle,
        restored: &RestoredCode,
    ) -> Result<(), crate::EngineError> {
        let failed = |error: zuse_doc::DocError| crate::EngineError::Other(error.to_string());
        let doc = handle.doc();
        let RestoredCode {
            marker_id,
            message_id,
            title,
            undone,
            can_undo,
        } = restored.clone();
        if doc
            .update_code_restore(&marker_id, undone, can_undo)
            .map_err(failed)?
        {
            return Ok(());
        }
        doc.push_message(&zuse_doc::SessionMessageEntry {
            duration_ms: None,
            id: marker_id.clone(),
            role: zuse_doc::MessageRole::System,
            parts: vec![zuse_doc::MessagePart::CodeRestored {
                id: marker_id,
                message_id,
                title,
                undone,
                can_undo,
            }],
            created_at: chrono::Utc::now().timestamp_millis(),
            device_id: self.doc_host.device_id().to_owned(),
            status: Some(zuse_doc::MessageStatus::Complete),
            continuation_of: None,
        })
        .map_err(failed)
    }
}

/// What the reply `message_id` answered, as one short line.
fn title(entries: &[zuse_doc::SessionMessageEntry], message_id: &str) -> String {
    let asked = entries
        .iter()
        .take_while(|entry| entry.id != message_id)
        .filter(|entry| entry.role == zuse_doc::MessageRole::User)
        .last();
    let text = asked.into_iter().flat_map(|entry| &entry.parts);
    let line = text
        .filter_map(|part| match part {
            zuse_doc::MessagePart::Text { text, .. } => {
                let shown = zuse_protocol::file_mentions::mention_display_text(text);
                let line = shown.lines().map(str::trim).find(|line| !line.is_empty());
                line.map(str::to_owned)
            }
            _ => None,
        })
        .next()
        .unwrap_or_default();
    if line.chars().count() <= TITLE_CHARS {
        return line;
    }
    let cut: String = line.chars().take(TITLE_CHARS).collect();
    format!("{}…", cut.trim_end())
}

/// What an agent working in the folder reads before its next prompt.
fn note(restored: &RestoredCode, files: &[RestoreFile], own: bool) -> String {
    let reply = match restored.title.as_str() {
        "" => "an earlier reply".to_owned(),
        title => format!("your reply to “{title}”"),
    };
    let mut text = match (restored.undone, own) {
        (false, true) => format!(
            "The user restored the files in this folder to how they were after {reply}. Changes made after it are gone from the files."
        ),
        (true, true) => format!(
            "The user undid restoring the files in this folder to {reply}. The changes made after that reply are back."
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
