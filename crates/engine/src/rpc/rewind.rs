//! Going back to a message you sent.
//!
//! The chat is stopped and held still while its agent, its files and its
//! messages go back, in that order: until the messages change nothing has been
//! lost, and a failure before that returns the files. What was removed is kept
//! on this computer until something new is sent.
use super::handoff::Neighbour;
use super::*;
use crate::diff_sync::FilesSince;
use crate::repos::CheckoutIdentity;
use crate::rewind::{AgentMemory, Removed};
use std::path::Path;
use zuse_doc::{MessageRole, SessionDoc, SessionMessageEntry};
use zuse_protocol::rewind::{
    FilesReason, RewindFiles, RewindMark, RewindOutcome, RewindPreview, RewindRequest,
    RewindTarget, UndoRewind,
};

type HeldChat = std::sync::Arc<crate::doc_host::ChatDocHandle>;

const GONE: &str = "This message is no longer in the chat.";
const ELSEWHERE: &str = "Open this chat on its own computer to change it.";

impl EngineRpc {
    pub(super) async fn preview_rewind(
        &self,
        target: RewindTarget,
    ) -> Result<RewindPreview, RpcError> {
        let chat = self.rewindable(&target.chat_id)?;
        let handle = self.doc_host.open(&chat.id).map_err(failed)?;
        if handle.doc().message_position(&target.message_id).is_none() {
            return Err(RpcError::Failed(GONE.into()));
        }
        Ok(RewindPreview {
            stops_work: self.sessions.works_in_folder(&chat.id),
            files: self.files_to_put_back(&chat, &target.message_id).await?,
        })
    }

    pub(super) async fn rewind_chat(
        &self,
        request: RewindRequest,
    ) -> Result<RewindOutcome, RpcError> {
        let chat = self.rewindable(&request.chat_id)?;
        let handle = self.doc_host.open(&chat.id).map_err(failed)?;
        if is_last(handle.doc(), &request.rewind_id) {
            return Ok(RewindOutcome::default());
        }
        if handle.doc().message_position(&request.message_id).is_none() {
            return Err(RpcError::Failed(GONE.into()));
        }
        let this = self.clone();
        to_the_end(async move {
            let (this, chat, request) = (&this, &chat, &request);
            let going = |handle: HeldChat| async move {
                let _still = this.stop_for_rewind(chat, &handle).await?;
                this.go_back(chat, &handle, request).await
            };
            let gone = this.doc_host.with_prompts_held(&chat.id, going).await;
            gone.map_err(failed)?
        })
        .await
    }

    async fn go_back(
        &self,
        chat: &zuse_protocol::Chat,
        handle: &crate::doc_host::ChatDocHandle,
        request: &RewindRequest,
    ) -> Result<RewindOutcome, RpcError> {
        let doc = handle.doc();
        let entries = doc.read_entries().map_err(|e| failed(e.into()))?;
        let gone = || RpcError::Failed(GONE.into());
        let from = doc.message_position(&request.message_id).ok_or_else(gone)?;
        let at = entries
            .iter()
            .rposition(|entry| entry.id == request.message_id && entry.role == MessageRole::User)
            .ok_or_else(gone)?;
        let (kept, cut) = entries.split_at(at);
        // Going back twice in a row is one step to undo.
        let earlier = doc.rewind().and_then(|mark| {
            let removed = Removed::read(self.repos.data_dir(), &chat.id)?;
            (removed.rewind_id == mark.id).then_some((mark, removed))
        });

        let agent = AgentMemory {
            session: self.sessions.agent_session(&chat.id),
            history_session: doc.fork_history_session(),
            history_owed: doc.history_owed(),
        };
        // A side chat's agent was once given the messages it was forked from.
        let was_given_history = agent
            .session
            .as_ref()
            .is_some_and(|session| agent.history_session.as_deref() == Some(session.id()));
        // An owed history is in no session yet, so there is nothing to copy.
        let session = match &agent.session {
            Some(session) if !kept.is_empty() && !agent.history_owed => {
                self.sessions
                    .agent_session_before(session, &entries, at)
                    .await
            }
            _ => None,
        };

        let mut files = None;
        if request.restore_files {
            let checkout = match self.own_worktree(chat).await? {
                Ok(checkout) => checkout,
                Err(_) => {
                    return Err(RpcError::Failed(
                        "The files can't be put back any more. Nothing was changed; try again."
                            .into(),
                    ));
                }
            };
            let put_back = self
                .diff_sync
                .put_files_back(&chat.id, &request.message_id, &checkout)
                .await
                .map_err(failed)?;
            files = Some((checkout, put_back));
        }
        let outcome = RewindOutcome {
            not_restored: files.iter().flat_map(|(_, files)| files.stays()).collect(),
        };

        let sent = |entries: &[SessionMessageEntry]| {
            entries
                .iter()
                .filter(|entry| entry.role == MessageRole::User)
                .count() as u32
        };
        let mut removed = Removed {
            rewind_id: request.rewind_id.clone(),
            entries: cut.to_vec(),
            agent,
            goal: doc.thread_goal(),
            context: doc.context_usage(),
        };
        let mut mark = RewindMark {
            id: request.rewind_id.clone(),
            after: kept.last().map(|entry| entry.id.clone()),
            removed: sent(cut),
            files: request.restore_files,
        };
        if let Some((earlier, first)) = earlier.clone() {
            removed.entries.extend(first.entries);
            removed = Removed {
                rewind_id: removed.rewind_id,
                entries: removed.entries,
                ..first
            };
            mark.removed += earlier.removed;
            mark.files |= earlier.files;
        }
        let stored = removed
            .write(self.repos.data_dir(), &chat.id)
            .and_then(|()| Ok(doc.remove_messages(from, &mark)?));
        if let Err(error) = stored {
            if let Some((checkout, put_back)) = files
                && let Err(error) = self
                    .diff_sync
                    .take_files_back(&chat.id, &checkout, put_back)
                    .await
            {
                tracing::warn!(chat = %chat.id, %error, "files not returned");
            }
            // The step back before this one can still be undone.
            if let Some((_, first)) = earlier {
                let _ = first.write(self.repos.data_dir(), &chat.id);
            }
            return Err(failed(error));
        }

        self.sessions.set_agent_session(&chat.id, session.as_ref());
        let recorded = (|| {
            match &session {
                Some(copy) if was_given_history => doc.set_fork_history_session(copy.id())?,
                Some(_) => {}
                None => doc.set_history_owed(!kept.is_empty())?,
            }
            doc.set_thread_goal(None)?;
            doc.clear_context_usage()
        })();
        recorded.map_err(|e: zuse_doc::DocError| failed(e.into()))?;
        self.after_rewind(chat, handle, kept.last())?;
        Ok(outcome)
    }

    pub(super) async fn undo_rewind(&self, request: UndoRewind) -> Result<RewindOutcome, RpcError> {
        let chat = self.rewindable(&request.chat_id)?;
        let this = self.clone();
        to_the_end(async move {
            let (this, chat, request) = (&this, &chat, &request);
            let returning = |handle: HeldChat| async move {
                // Too late is said before anything newer is stopped.
                let (mark, removed) = this.undoable(chat, &handle, &request.rewind_id)?;
                let _still = this.stop_for_rewind(chat, &handle).await?;
                this.go_forward(chat, &handle, mark, removed).await
            };
            let returned = this.doc_host.with_prompts_held(&chat.id, returning).await;
            returned.map_err(failed)?
        })
        .await
    }

    /// What `rewind_id` removed, while it is the chat's last step.
    fn undoable(
        &self,
        chat: &zuse_protocol::Chat,
        handle: &crate::doc_host::ChatDocHandle,
        rewind_id: &str,
    ) -> Result<(RewindMark, Removed), RpcError> {
        handle
            .doc()
            .rewind()
            .filter(|mark| mark.id == rewind_id)
            .and_then(|mark| Some((mark, Removed::read(self.repos.data_dir(), &chat.id)?)))
            .filter(|(_, removed)| removed.rewind_id == rewind_id)
            .ok_or_else(|| {
                RpcError::Failed("Something was sent since, so this can't be undone.".into())
            })
    }

    async fn go_forward(
        &self,
        chat: &zuse_protocol::Chat,
        handle: &crate::doc_host::ChatDocHandle,
        mark: RewindMark,
        removed: Removed,
    ) -> Result<RewindOutcome, RpcError> {
        let doc = handle.doc();
        let mut not_restored = Vec::new();
        if mark.files {
            let checkout = self.checkout(chat).await.map_err(failed)?;
            // Edits by others stay, but not ones made while files are written.
            let others = self.chats_in_folder(chat, checkout.root.clone()).await?;
            if others
                .iter()
                .any(|it| self.sessions.works_in_folder(&it.id))
            {
                return Err(RpcError::Failed(
                    "Another chat is working in this folder. Try again when it is done.".into(),
                ));
            }
            not_restored = self
                .diff_sync
                .undo_put_back(&chat.id, &checkout)
                .await
                .map_err(failed)?;
        }
        let returned = (|| {
            doc.return_messages(&removed.entries)?;
            if let Some(session) = &removed.agent.history_session {
                doc.set_fork_history_session(session)?;
            }
            doc.set_history_owed(removed.agent.history_owed)?;
            doc.set_thread_goal(removed.goal.as_ref())?;
            match &removed.context {
                Some(usage) => {
                    doc.update_context_usage(usage.tokens, usage.window)?;
                    doc.set_cached_until(usage.cached_until)
                }
                None => Ok(()),
            }
        })();
        returned.map_err(|e: zuse_doc::DocError| failed(e.into()))?;
        self.sessions
            .set_agent_session(&chat.id, removed.agent.session.as_ref());
        self.after_rewind(chat, handle, removed.entries.last())?;
        Removed::forget(self.repos.data_dir(), &chat.id);
        Ok(RewindOutcome { not_restored })
    }

    /// The chat, when this computer may change its history.
    fn rewindable(&self, chat_id: &str) -> Result<zuse_protocol::Chat, RpcError> {
        let chat = self
            .workspace
            .chat(chat_id)
            .map_err(failed)?
            .ok_or_else(|| RpcError::Failed("This chat no longer exists.".into()))?;
        if chat.device_id != self.doc_host.device_id() || self.sessions.chat_move(chat_id).is_some()
        {
            return Err(RpcError::Failed(ELSEWHERE.into()));
        }
        if chat.archived {
            return Err(RpcError::Failed("Unarchive this chat first.".into()));
        }
        // The server decides what a cloud chat holds, and an Intern keeps its
        // own record of its conversation.
        let intern = self
            .interns
            .as_ref()
            .is_some_and(|interns| interns.coordinator(chat_id).ok().flatten().is_some());
        if self.doc_host.canonical_cloud_commands() || intern {
            return Err(RpcError::Failed(
                "This chat can't go back to an earlier message.".into(),
            ));
        }
        Ok(chat)
    }

    /// End the chat's agent, also one waiting between turns: it still knows
    /// what is about to go. New work waits until the fence is dropped.
    async fn stop_for_rewind(
        &self,
        chat: &zuse_protocol::Chat,
        handle: &HeldChat,
    ) -> Result<crate::sessions::HandoffFence, RpcError> {
        let still = self
            .fence_and_stop(&chat.id, ELSEWHERE, Vec::new(), Some(handle.clone()))
            .await?;
        // The queue waits too: its messages were written for what is going.
        self.doc_host
            .stop_turn_for_handoff(handle)
            .await
            .map_err(failed)?;
        if self.sessions.has_run(&chat.id) {
            return Err(RpcError::Failed(
                "The agent did not stop in time. Try again.".into(),
            ));
        }
        self.sessions.clear_failed_status(&chat.id);
        Ok(still.fence)
    }

    fn after_rewind(
        &self,
        chat: &zuse_protocol::Chat,
        handle: &crate::doc_host::ChatDocHandle,
        last: Option<&SessionMessageEntry>,
    ) -> Result<(), RpcError> {
        self.workspace
            .note_message(&chat.id, &last.map(text).unwrap_or_default());
        self.doc_host.flush_chat_checked(handle).map_err(failed)
    }

    async fn files_to_put_back(
        &self,
        chat: &zuse_protocol::Chat,
        message: &str,
    ) -> Result<RewindFiles, RpcError> {
        let checkout = match self.own_worktree(chat).await? {
            Ok(checkout) => checkout,
            Err(reason) => return Ok(RewindFiles::Unavailable { reason }),
        };
        let since = self
            .diff_sync
            .files_since(&chat.id, message, &checkout)
            .await
            .unwrap_or_else(|error| {
                tracing::warn!(chat = %chat.id, %error, "saved files unavailable");
                FilesSince::Unknown
            });
        Ok(match since {
            FilesSince::Same => RewindFiles::Unchanged,
            FilesSince::Unknown => RewindFiles::Unavailable {
                reason: FilesReason::NoSnapshot,
            },
            FilesSince::Changed { count, files } => RewindFiles::Changed { count, files },
        })
    }

    async fn checkout(
        &self,
        chat: &zuse_protocol::Chat,
    ) -> Result<CheckoutIdentity, crate::EngineError> {
        let cwd = chat.cwd.clone().unwrap_or_default();
        let folder = crate::repos::map_chat_cwd(&cwd, &self.repos.scratch_root())
            .map_err(crate::EngineError::Other)?;
        self.repos.checkout_identity(Path::new(&folder)).await
    }

    /// The chat's worktree, when putting its files back can hurt nobody else.
    async fn own_worktree(
        &self,
        chat: &zuse_protocol::Chat,
    ) -> Result<Result<CheckoutIdentity, FilesReason>, RpcError> {
        let Ok(checkout) = self.checkout(chat).await else {
            return Ok(Err(FilesReason::NotAWorktree));
        };
        if crate::workspace_host::linked_worktree_root(&checkout.root).is_none() {
            return Ok(Err(FilesReason::NotAWorktree));
        }
        let shared = |other: &Neighbour| other.inside || self.sessions.works_in_folder(&other.id);
        if self
            .chats_in_folder(chat, checkout.root.clone())
            .await?
            .iter()
            .any(shared)
        {
            return Ok(Err(FilesReason::Shared));
        }
        if self
            .diff_sync
            .has_conflicts(&checkout.root)
            .await
            .map_err(failed)?
        {
            return Ok(Err(FilesReason::Conflicts));
        }
        Ok(Ok(checkout))
    }
}

/// Whether `rewind_id` is the chat's last rewind and nothing followed it.
fn is_last(doc: &SessionDoc, rewind_id: &str) -> bool {
    doc.rewind().is_some_and(|mark| mark.id == rewind_id)
}

fn text(entry: &SessionMessageEntry) -> String {
    entry
        .parts
        .iter()
        .filter_map(|part| match part {
            zuse_doc::MessagePart::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

/// A started change finishes even when the client that asked goes away.
async fn to_the_end<T: Send + 'static>(
    change: impl Future<Output = Result<T, RpcError>> + Send + 'static,
) -> Result<T, RpcError> {
    tokio::spawn(change)
        .await
        .map_err(|error| RpcError::Failed(error.to_string()))?
}

fn failed(error: crate::EngineError) -> RpcError {
    RpcError::Failed(error.to_string())
}
