//! `MoveChatToCloud`: move a chat of this computer to a new cloud computer.
//!
//! ```text
//! hold the chat here ─┬─▶ start the computer (account image, the repo)
//!                     └─▶ stop its turn + capture (format 2)
//!   ─▶ handoff record + PUT links ─▶ sealed parts straight to storage
//!   ─▶ commit ─▶ computer: claim, download, fetch base, restore, import
//!   ─▶ completed ─▶ chat here "Moved to Cloud" ─▶ continue the turn there
//! ```
//!
//! The mirror of `rpc::cloud_move`. No byte of the checkpoint passes through
//! the API and nothing is pushed to the Git host: the computer fetches the
//! base from the host and applies the checkpoint on top. The chat here stays
//! inactive (its agent runs nothing) until it is moved back.
use super::*;
use crate::cloud::handoff::{self as transfer, ToCloud};
use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
use zuse_protocol::cloud_handoff::{self as api, State};
use zuse_protocol::cloud_task_commands as commands;
use zuse_protocol::handoff::{
    LocalChatMoveRequest, LocalMove, MoveChatToCloudRequest, MoveProgress, MoveStage, MoveTimings,
};

mod receive;
pub use receive::Received;
#[cfg(test)]
mod tests;

const POLL: Duration = Duration::from_millis(500);
/// Within the server's own deadline for an unfinished handoff; it includes
/// the new computer's start.
const IMPORT_WAIT: Duration = Duration::from_secs(25 * 60);

type Moves = Mutex<HashMap<String, tokio::sync::watch::Receiver<MoveProgress>>>;
fn moves() -> &'static Moves {
    static MOVES: OnceLock<Moves> = OnceLock::new();
    MOVES.get_or_init(Moves::default)
}

fn failed(error: impl std::fmt::Display) -> RpcError {
    RpcError::Failed(error.to_string())
}

/// The new computer's request: the caller's choice of project, agent and
/// size, without a first message (the chat brings its own history), keyed
/// by the move so a retry finds the same computer.
fn computer_request(
    request: &MoveChatToCloudRequest,
) -> anyhow::Result<zuse_protocol::cloud::CloudWorkspaceCreateRequest> {
    let mut create: zuse_protocol::cloud::CloudWorkspaceCreateRequest =
        serde_json::from_value(request.create.clone())
            .map_err(|_| anyhow::anyhow!("Choose a cloud project for this chat."))?;
    anyhow::ensure!(
        !create.project_id.is_empty() && !create.provider_id.is_empty(),
        "Choose a cloud project for this chat."
    );
    create.first_message = None;
    create.attachments.clear();
    create.pending_attachments.clear();
    create.fork_source = None;
    create.purpose = request
        .expected_organization_id
        .as_ref()
        .map(|_| zuse_protocol::handoff::WORKSPACE_MOVE_PURPOSE.to_owned());
    create.local_device_id = None;
    create.idempotency_key = format!("handoff:{}", request.request_id);
    Ok(create)
}

/// What the computer is asked to do once the chat is there: a turn the
/// move stopped continues first, then the messages queued here, in order.
/// Without an interrupted turn nothing starts on its own, and carried
/// messages keep the queue's pause.
fn continuation(
    conversation: &serde_json::Value,
    session: &str,
    handoff: &str,
) -> Vec<commands::Request> {
    let (rows, paused) =
        super::cloud_move::moved_queue(conversation, Vec::new(), false, session, "");
    if rows.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let command = |suffix: String, action| commands::Request {
        command_id: format!("{handoff}:{suffix}"),
        session_id: session.to_owned(),
        action,
        wake: commands::WakePolicy::PreserveSleep,
    };
    if paused {
        out.push(command(
            "pause".into(),
            commands::Action::PauseQueue { paused: true },
        ));
    }
    for (index, row) in rows.into_iter().enumerate() {
        out.push(command(
            format!("queue:{index}"),
            commands::Action::Queue {
                queue_id: row.id.clone(),
                message_id: row.id,
                input: commands::Input {
                    run_selection: None,
                    text: row.text,
                    attachments: Vec::new(),
                    computer_files: Vec::new(),
                    file_refs: Vec::new(),
                    skill_refs: Vec::new(),
                    annotations: Vec::new(),
                    as_goal: false,
                    source: None,
                },
                hold_for_turn_end: false,
                join_turn: false,
            },
        ));
    }
    out
}

/// The delete command for the computer a failed move started, stable per
/// move so a repeated delete is the same request.
fn discard_command(request_id: &str) -> String {
    format!("handoff-discard:{request_id}")
}

impl EngineRpc {
    pub(super) async fn move_chat_to_cloud(
        &self,
        mut params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        if let Some(object) = params.as_object_mut() {
            object.remove("targetDeviceId");
        }
        let request: MoveChatToCloudRequest = parse_params(params)?;
        uuid::Uuid::parse_str(&request.request_id)
            .map_err(|_| RpcError::BadParams("Invalid handoff request ID".into()))?;
        if !self.doc_host.native_provider_import_allowed() {
            return Err(RpcError::Failed(
                "A cloud computer's chats are already in the cloud.".into(),
            ));
        }
        if let Some(existing) = moves()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&request.request_id)
            .cloned()
        {
            return Ok(RpcReply::Stream(super::cloud_move::progress_stream(
                existing,
            )));
        }
        let auth = crate::cloud::identity::CloudIdentity::workspace(self.auth()?.clone())
            .with_account(self.account.clone());
        let server = transfer::ToCloudApi::new(
            auth,
            &request.expected_account_id,
            request.expected_organization_id.as_deref(),
        )
        .map_err(failed)?;
        let (sender, receiver) =
            tokio::sync::watch::channel(MoveProgress::at(MoveStage::Preparing));
        moves()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(request.request_id.clone(), receiver.clone());
        let this = self.clone();
        tokio::spawn(async move {
            let id = request.request_id.clone();
            let _ = this.run_to_cloud(&server, &request, &sender).await;
            tokio::time::sleep(Duration::from_secs(60)).await;
            moves()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&id);
        });
        Ok(RpcReply::Stream(super::cloud_move::progress_stream(
            receiver,
        )))
    }

    /// `LocalChatMove`: where a chat of this computer moved, or null.
    pub(super) async fn local_chat_move(
        &self,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        let request: LocalChatMoveRequest = parse_params(params)?;
        RpcReply::value(&self.sessions.chat_move(&request.chat_id))
    }

    /// Every chat of this computer that moved or is moving.
    pub(super) fn local_chat_moves(&self) -> std::collections::BTreeMap<String, LocalMove> {
        let Ok(chats) = self.workspace.read_chats() else {
            return Default::default();
        };
        chats
            .into_iter()
            .filter(|chat| chat.device_id == self.doc_host.device_id())
            .filter_map(|chat| Some((chat.id.clone(), self.sessions.chat_move(&chat.id)?)))
            .collect()
    }

    /// A move back finished: chats here that moved into that cloud
    /// conversation now name the chat that continues them.
    pub(crate) fn note_moved_back(&self, workspace: &str, session: &str, chat: &str) {
        let Ok(chats) = self.workspace.read_chats() else {
            return;
        };
        for row in chats {
            let Some(mut moved) = self.sessions.chat_move(&row.id) else {
                continue;
            };
            if moved.workspace_id == workspace && moved.session_id == session {
                moved.returned_chat_id = Some(chat.to_owned());
                if let Err(error) = self.sessions.set_chat_move(&row.id, Some(&moved)) {
                    tracing::warn!(error = %error, "Moved-back chat not recorded");
                }
            }
        }
    }

    /// Run one move and report every step on `progress`. The last value is
    /// `done` or `failed`; a failure before the computer restored the chat
    /// is recorded on the handoff and leaves the chat here active again.
    pub(crate) async fn run_to_cloud(
        &self,
        server: &dyn ToCloud,
        request: &MoveChatToCloudRequest,
        progress: &tokio::sync::watch::Sender<MoveProgress>,
    ) -> MoveProgress {
        let mut handoff_id = None;
        let mut held = None;
        let mut started_computer = None;
        let result = self
            .to_cloud_steps(
                server,
                request,
                progress,
                &mut handoff_id,
                &mut held,
                &mut started_computer,
            )
            .await;
        let last = match result {
            Ok(done) => done,
            Err(error) => {
                let reason = error.to_string();
                tracing::warn!(reason = %reason, "Move to the cloud failed");
                if let Some(handoff) = &handoff_id
                    && let Err(error) = server.fail(handoff, &reason).await
                {
                    tracing::warn!(error = %error, "Handoff failure not recorded");
                }
                // The computer this move started holds no chat: it goes, so
                // no empty cloud chat stays behind and no machine runs on.
                if let Some(workspace) = &started_computer
                    && let Err(error) = server
                        .discard_computer(workspace, &discard_command(&request.request_id))
                        .await
                {
                    tracing::warn!(error = %error, "Unused cloud computer not deleted");
                }
                // The chat stays here: it takes messages again.
                if let Some(queue_paused) = held {
                    if let Err(error) = self.sessions.set_chat_move(&request.chat_id, None) {
                        tracing::warn!(error = %error, "Chat hold not released");
                    }
                    let _ = self
                        .doc_host
                        .release_moved_queue(&request.chat_id, queue_paused);
                }
                MoveProgress {
                    handoff_id,
                    error: Some(reason),
                    ..MoveProgress::at(MoveStage::Failed)
                }
            }
        };
        progress.send_replace(last.clone());
        last
    }

    async fn to_cloud_steps(
        &self,
        server: &dyn ToCloud,
        request: &MoveChatToCloudRequest,
        progress: &tokio::sync::watch::Sender<MoveProgress>,
        handoff_id: &mut Option<String>,
        held: &mut Option<bool>,
        started_computer: &mut Option<String>,
    ) -> anyhow::Result<MoveProgress> {
        let started = Instant::now();
        let device = self.doc_host.device_id().to_owned();
        let chat = self
            .workspace
            .chat(&request.chat_id)?
            .ok_or_else(|| anyhow::anyhow!("The chat to move is missing."))?;
        anyhow::ensure!(
            chat.device_id == device && !chat.archived,
            "Move a chat from the computer it runs on."
        );
        if let Some(moved) = self.sessions.chat_move(&chat.id) {
            // A retry of a finished move: the chat is already there.
            if !moved.moving && moved.returned_chat_id.is_none() {
                return Ok(MoveProgress {
                    handoff_id: Some(moved.handoff_id),
                    chat_id: Some(moved.session_id),
                    workspace_id: Some(moved.workspace_id),
                    ..MoveProgress::at(MoveStage::Done)
                });
            }
            anyhow::ensure!(!moved.moving, "This chat is already moving to the cloud.");
            anyhow::bail!("This chat already moved. Continue in the chat that moved back.");
        }
        let create = computer_request(request)?;
        let step = |stage: MoveStage, handoff: Option<&str>, workspace: Option<&str>| {
            progress.send_replace(MoveProgress {
                handoff_id: handoff.map(str::to_owned),
                workspace_id: workspace.map(str::to_owned),
                ..MoveProgress::at(stage)
            });
        };
        // Held from here: nothing new runs in the chat while it moves.
        let queue_paused = self
            .doc_host
            .open(&chat.id)
            .map(|doc| doc.queue_paused())
            .unwrap_or(false);
        let mut moved = LocalMove {
            handoff_id: String::new(),
            workspace_id: String::new(),
            session_id: String::new(),
            destination_name: api::CLOUD_NAME.into(),
            moved_at: crate::now_ms(),
            expected_account_id: request.expected_account_id.clone(),
            expected_organization_id: request.expected_organization_id.clone(),
            returned_chat_id: None,
            moving: true,
        };
        self.sessions.set_chat_move(&chat.id, Some(&moved))?;
        *held = Some(queue_paused);

        // The computer starts while the chat is captured here.
        let (computer, capture) = tokio::join!(
            server.create_computer(&create),
            self.capture_chat_handoff_with(&chat.id, Default::default(), true)
        );
        let (workspace, session) = computer?;
        *started_computer = Some(workspace.clone());
        // The app keeps the chat's own row for the new computer's chat.
        step(MoveStage::Preparing, None, Some(&workspace));
        let capture = capture.map_err(|e| anyhow::anyhow!("{e}"))?;
        // The chat keeps its name there, and the record names where it is
        // going while it moves (the app shows one chat, not two).
        moved.workspace_id = workspace.clone();
        moved.session_id = session.clone();
        self.sessions.set_chat_move(&chat.id, Some(&moved))?;
        if let Some(title) = chat.title.as_deref().filter(|t| !t.trim().is_empty())
            && let Err(error) = server.name_computer(&workspace, title).await
        {
            tracing::warn!(error = %error, "Cloud chat not named after the moved chat");
        }
        // Carried messages run on the computer, never here.
        self.doc_host.pause_chat_queue(&chat.id)?;
        let prepare_ms = started.elapsed().as_millis() as u64;
        let manifest = &capture.checkpoint.manifest;
        let source = api::Source {
            head: manifest.head.clone(),
            head_tree: manifest.head_tree.clone(),
            worktree_tree: manifest.worktree_tree.clone(),
            base: manifest.base.clone(),
            branch: manifest.branch.clone(),
        };
        step(MoveStage::Uploading, None, Some(&workspace));
        let uploading = Instant::now();
        let started_handoff = server
            .start(
                &workspace,
                &api::CreateToCloud {
                    session_id: session.clone(),
                    source_device_id: device.clone(),
                    source_chat_id: chat.id.clone(),
                    idempotency_key: request.request_id.clone(),
                    size_bytes: capture.checkpoint.size_bytes,
                    sha256: capture.checkpoint.sha256.clone(),
                    source,
                },
            )
            .await?;
        let mut handoff = started_handoff.handoff;
        anyhow::ensure!(
            handoff.direction == api::Direction::ToCloud
                && handoff.workspace_id == workspace
                && handoff.session_id == session,
            "The cloud service sent another handoff."
        );
        let id = handoff.handoff_id.clone();
        *handoff_id = Some(id.clone());
        step(MoveStage::Uploading, Some(&id), Some(&workspace));
        if handoff.state == State::Uploading {
            transfer::upload(&started_handoff.links, capture.checkpoint.file.path()).await?;
            handoff = server.commit(&id).await?;
        }
        let upload_ms = uploading.elapsed().as_millis() as u64;
        let conversation = manifest.conversation.clone();
        let size_bytes = capture.checkpoint.size_bytes;
        drop(capture);

        step(MoveStage::Restoring, Some(&id), Some(&workspace));
        let restoring = Instant::now();
        if handoff.state == State::Uploaded {
            server.import(&workspace, &handoff).await?;
        }
        let deadline = Instant::now() + IMPORT_WAIT;
        loop {
            match handoff.state {
                State::Completed => {
                    // The chat is there now: the computer stays.
                    *started_computer = None;
                    break;
                }
                State::Failed => {
                    *handoff_id = None;
                    anyhow::bail!(
                        "{}",
                        handoff
                            .error
                            .clone()
                            .unwrap_or_else(|| "The cloud computer couldn't take this chat.".into())
                    );
                }
                _ => {}
            }
            anyhow::ensure!(
                Instant::now() < deadline,
                "The cloud computer took too long to take the chat."
            );
            tokio::time::sleep(POLL).await;
            handoff = server.get(&id).await?;
        }
        let restore_ms = restoring.elapsed().as_millis() as u64;

        // Moved: from here the chat lives on the computer.
        step(MoveStage::Starting, Some(&id), Some(&workspace));
        moved.handoff_id = id.clone();
        moved.workspace_id = workspace.clone();
        moved.session_id = session.clone();
        moved.moved_at = crate::now_ms();
        moved.moving = false;
        self.sessions.set_chat_move(&chat.id, Some(&moved))?;
        if let Some(shared) = &self.shared_chats {
            shared.chat_moved();
        }
        *held = None;
        for command in continuation(&conversation, &session, &id) {
            if let Err(error) = server.command(&workspace, command).await {
                // The chat moved either way; its queue shows what is left.
                tracing::warn!(error = %error, "Continuing on the cloud computer deferred");
                break;
            }
        }
        let timings = MoveTimings {
            prepare_ms,
            upload_ms,
            download_ms: 0,
            restore_ms,
            total_ms: started.elapsed().as_millis() as u64,
            size_bytes,
        };
        tracing::info!(handoff = %id, ?timings, "Chat moved to the cloud");
        Ok(MoveProgress {
            handoff_id: Some(id),
            chat_id: Some(session),
            workspace_id: Some(workspace),
            timings: Some(timings),
            ..MoveProgress::at(MoveStage::Done)
        })
    }
}
