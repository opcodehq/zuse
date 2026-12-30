//! Make a chat safe to capture without stopping the rest of the computer.
//!
//! A capture reads the chat's folder, so it must never run while an agent
//! writes there. Only chats working in the same folder (the same worktree,
//! a folder inside it, or one containing it) can do that; chats in other
//! folders keep running. A running turn of the chat itself is stopped the
//! way the Stop button stops it, then the capture proceeds.
use super::*;
use std::path::{Path, PathBuf};

/// What a handoff did to the chat's turn: it moves with the checkpoint, so
/// the destination continues an interrupted turn and its agent learns that a
/// pending approval was cancelled.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct HandoffTurn {
    /// A turn was running and the handoff stopped it.
    pub interrupted: bool,
    /// The turn was waiting on an approval or question, now cancelled.
    pub approval_cancelled: bool,
}

/// Why a capture is refused while another chat works in its folder.
pub fn same_folder(title: &str) -> String {
    format!("“{title}” is working in the same folder.")
}

pub(in crate::rpc) struct Prepared {
    pub chat: zuse_protocol::Chat,
    /// Holds the folder's chats still until the capture has read it.
    pub fence: crate::sessions::HandoffFence,
    pub turn: HandoffTurn,
    /// The queue was paused before the handoff touched it.
    pub queue_paused: bool,
}

/// The folder a capture of `cwd` reads: its Git worktree, else itself.
fn capture_root(cwd: &Path) -> PathBuf {
    let canonical = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    std::process::Command::new("git")
        .arg("-C")
        .arg(&canonical)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| PathBuf::from(String::from_utf8_lossy(&output.stdout).trim()))
        .filter(|root| !root.as_os_str().is_empty())
        .map(|root| std::fs::canonicalize(&root).unwrap_or(root))
        .unwrap_or(canonical)
}

/// One folder holds the other: an agent in either can write the capture's
/// files.
fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

/// The chat's queued messages, as they move. `lenient` (a move to a
/// device): attached files stay behind, named in the text.
pub(super) fn queued_rows(
    doc: &crate::doc_host::ChatDocHandle,
    lenient: bool,
) -> Result<Vec<serde_json::Value>, RpcError> {
    let rows = doc
        .doc()
        .read_queue()
        .map_err(|e| RpcError::Failed(e.to_string()))?;
    rows.into_iter()
        .map(|row| {
            let mut text = row.text;
            if !row.attachments.is_empty() {
                if !lenient {
                    return Err(RpcError::Failed(
                        "Checkpoint handoff does not support queued messages with attached files yet."
                            .into(),
                    ));
                }
                for path in &row.attachments {
                    let name = Path::new(path)
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.clone());
                    text.push_str(&format!("\n\n[Attachment: {name}]"));
                }
            }
            Ok(serde_json::json!({
                "id": row.id,
                "text": text,
                "issuedAt": row.issued_at,
            }))
        })
        .collect()
}

/// Another chat of this computer whose folder holds, or is inside, a chat's.
pub(in crate::rpc) struct Neighbour {
    pub id: String,
    pub title: String,
    /// It works in the folder itself or below it.
    pub inside: bool,
}

impl EngineRpc {
    pub(in crate::rpc) async fn chats_in_folder(
        &self,
        chat: &zuse_protocol::Chat,
        folder: PathBuf,
    ) -> Result<Vec<Neighbour>, RpcError> {
        let others: Vec<(String, Option<String>, String)> = self
            .workspace
            .read_chats()
            .map_err(|e| RpcError::Failed(e.to_string()))?
            .into_iter()
            .filter(|other| {
                other.id != chat.id && other.device_id == chat.device_id && !other.archived
            })
            .filter_map(|other| Some((other.id, other.title, other.cwd?)))
            .collect();
        let scratch = self.repos.scratch_root();
        tokio::task::spawn_blocking(move || {
            let root = capture_root(&folder);
            others
                .into_iter()
                .filter_map(|(id, title, folder)| {
                    let folder = crate::repos::map_chat_cwd(&folder, &scratch).ok()?;
                    let folder = PathBuf::from(folder);
                    let folder = std::fs::canonicalize(&folder).unwrap_or(folder);
                    overlaps(&folder, &root).then(|| Neighbour {
                        id,
                        title: title
                            .filter(|t| !t.trim().is_empty())
                            .unwrap_or_else(|| "Another chat".into()),
                        inside: folder.starts_with(&root),
                    })
                })
                .collect()
        })
        .await
        .map_err(|_| RpcError::Failed("The chat's folder could not be checked.".into()))
    }

    /// Make `chat_id` safe to capture and fence its folder. `stop`: a running
    /// turn of the chat is stopped (queue paused, held messages kept queued)
    /// and settled. Without it a running turn refuses with [`CHAT_RUNNING`],
    /// for callers that wait for a stop admitted elsewhere.
    pub(super) async fn prepare_handoff_capture(
        &self,
        chat_id: &str,
        stop: bool,
        elsewhere: &str,
    ) -> Result<Prepared, RpcError> {
        let failed = |e: crate::EngineError| RpcError::Failed(e.to_string());
        let device = self.doc_host.device_id().to_owned();
        let chat = self
            .workspace
            .chat(chat_id)
            .map_err(failed)?
            .ok_or_else(|| RpcError::Failed("The chat to move is missing.".into()))?;
        if chat.device_id != device || chat.archived {
            return Err(RpcError::Failed(elsewhere.into()));
        }
        let cwd = chat
            .cwd
            .clone()
            .ok_or_else(|| RpcError::Failed("This chat has no working folder.".into()))?;
        // Folders are resolved before the computer-wide lock is taken.
        let neighbours = self
            .chats_in_folder(&chat, PathBuf::from(cwd))
            .await?
            .into_iter()
            .map(|other| (other.id, other.title))
            .collect::<Vec<_>>();
        if stop {
            self.doc_host
                .clone()
                .with_queue_held(chat_id, |handle| {
                    self.fence_and_stop(chat_id, elsewhere, neighbours, Some(handle))
                })
                .await
                .map_err(failed)?
        } else {
            self.fence_and_stop(chat_id, elsewhere, neighbours, None)
                .await
        }
    }

    pub(in crate::rpc) async fn fence_and_stop(
        &self,
        chat_id: &str,
        elsewhere: &str,
        neighbours: Vec<(String, String)>,
        handle: Option<std::sync::Arc<crate::doc_host::ChatDocHandle>>,
    ) -> Result<Prepared, RpcError> {
        let failed = |e: crate::EngineError| RpcError::Failed(e.to_string());
        // Held only to check and fence: archive and new turns take it too,
        // so nothing starts in between. Turns in other folders go on.
        let exclusive = self.sessions.archive_exclusive().await;
        let chat = self
            .workspace
            .chat(chat_id)
            .map_err(failed)?
            .ok_or_else(|| RpcError::Failed("The chat to move is missing.".into()))?;
        if chat.device_id != self.doc_host.device_id() || chat.archived {
            return Err(RpcError::Failed(elsewhere.into()));
        }
        if let Some((_, title)) = neighbours
            .iter()
            .find(|(id, _)| self.sessions.works_in_folder(id))
        {
            return Err(RpcError::Failed(same_folder(title)));
        }
        let busy = self.sessions.works_in_folder(&chat.id);
        let Some(handle) = handle.filter(|_| busy) else {
            if busy {
                return Err(RpcError::Failed(CHAT_RUNNING.into()));
            }
            let fence = self.sessions.fence_for_handoff(
                std::iter::once(chat.id.clone()).chain(neighbours.into_iter().map(|(id, _)| id)),
            );
            drop(exclusive);
            let queue_paused = self
                .doc_host
                .open(&chat.id)
                .map(|doc| doc.queue_paused())
                .unwrap_or(false);
            return Ok(Prepared {
                chat,
                fence,
                turn: HandoffTurn::default(),
                queue_paused,
            });
        };
        let awaiting = self
            .sessions
            .session_status(&chat.id)
            .is_some_and(|s| s.status == zuse_protocol::SessionStatus::AwaitingInput);
        let turn = HandoffTurn {
            interrupted: self.sessions.turn_in_flight(&chat.id),
            approval_cancelled: awaiting,
        };
        let queue_paused = handle.queue_paused();
        let fence = self.sessions.fence_for_handoff(
            std::iter::once(chat.id.clone()).chain(neighbours.into_iter().map(|(id, _)| id)),
        );
        drop(exclusive);
        // Stop as the Stop button does, then wait for the turn's last
        // transcript writes. A turn admitted just before the fence is
        // stopped too once it registers.
        const SETTLE: std::time::Duration = std::time::Duration::from_secs(15);
        let deadline = tokio::time::Instant::now() + SETTLE;
        loop {
            if self.sessions.turn_in_flight(&chat.id)
                || self.sessions.holds_background_work(&chat.id)
                || self.sessions.has_run(&chat.id)
            {
                self.doc_host
                    .stop_turn_for_handoff(&handle)
                    .await
                    .map_err(failed)?;
            }
            if !self.sessions.works_in_folder(&chat.id) && !self.sessions.has_run(&chat.id) {
                break;
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(RpcError::Failed(
                    "This turn did not stop in time. Try again.".into(),
                ));
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        self.doc_host.flush_chat_checked(&handle).map_err(failed)?;
        Ok(Prepared {
            chat,
            fence,
            turn,
            queue_paused,
        })
    }
}
