//! `MoveCloudChat`: move a cloud chat to this computer.
//!
//! ```text
//! create handoff ─▶ interrupt the turn ─▶ computer exports + uploads
//!   ─▶ poll until uploaded ─▶ claim ─▶ download parts from storage
//!   ─▶ folder (worktree of the user's clone, else a clone) + base fetch
//!   ─▶ restore staged/unstaged/untracked ─▶ adopt the chat here
//!   ─▶ "what moved" note ─▶ complete (the computer hibernates)
//! ```
//!
//! The move runs detached from the request, so closing the popover never
//! stops it half way; the same request id follows it again.
use super::*;
use crate::cloud::handoff::{self as transfer, Server};
use sha2::Digest as _;
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
use zuse_protocol::cloud_handoff::{self as api, State};
use zuse_protocol::handoff::{MoveCloudChatRequest, MoveProgress, MoveStage, MoveTimings};

const POLL: Duration = Duration::from_millis(500);
/// Within the server's own deadline for an unfinished handoff.
const UPLOAD_WAIT: Duration = Duration::from_secs(25 * 60);

/// Where moved chats land on this computer.
pub(crate) struct Destination {
    /// `~/zuse/cloud/handoff`.
    pub root: PathBuf,
    pub stores: crate::handoff_sessions::Stores,
}

type Moves = Mutex<HashMap<String, tokio::sync::watch::Receiver<MoveProgress>>>;
fn moves() -> &'static Moves {
    static MOVES: OnceLock<Moves> = OnceLock::new();
    MOVES.get_or_init(Moves::default)
}

fn failed(error: impl std::fmt::Display) -> RpcError {
    RpcError::Failed(error.to_string())
}

/// The local id of a chat moved by `handoff`: the same on every retry.
pub(crate) fn moved_chat_id(handoff: &str) -> String {
    let digest = format!("{:x}", sha2::Sha256::digest(handoff.as_bytes()));
    format!("moved-{}", &digest[..24])
}

pub(super) fn progress_stream(
    receiver: tokio::sync::watch::Receiver<MoveProgress>,
) -> futures::stream::BoxStream<'static, serde_json::Value> {
    futures::stream::unfold(
        (receiver, false, false),
        |(mut rx, emitted, ended)| async move {
            if ended {
                return None;
            }
            if emitted && rx.changed().await.is_err() {
                return None;
            }
            let progress = rx.borrow_and_update().clone();
            let end = matches!(progress.stage, MoveStage::Done | MoveStage::Failed);
            Some((serde_json::to_value(progress).ok()?, (rx, true, end)))
        },
    )
    .boxed()
}

/// What the destination says to continue a turn the move stopped.
pub(crate) const CONTINUE_PROMPT: &str = "Continue the task that was interrupted by the move.";

/// The queue a moved chat starts with, and whether it stays paused. A turn
/// the move stopped continues first (the "what moved" note leads its
/// prompt), then the messages queued on the source, in order, then the
/// messages still queued on the server (`carried`, in order). Without an
/// interrupted turn nothing starts on its own: carried messages keep the
/// source's pause (either queue's).
pub(crate) fn moved_queue(
    conversation: &serde_json::Value,
    carried: Vec<zuse_doc::QueuedMessage>,
    carried_paused: bool,
    chat_id: &str,
    device: &str,
) -> (Vec<zuse_doc::QueuedMessage>, bool) {
    let interrupted = conversation["interrupted"] == true;
    let mut rows = Vec::new();
    if interrupted {
        let mut message =
            zuse_doc::QueuedMessage::new(format!("{chat_id}-continue"), CONTINUE_PROMPT, device);
        message.issued_at = crate::now_ms();
        rows.push(message);
    }
    for row in conversation["queued"].as_array().into_iter().flatten() {
        let (Some(id), Some(text)) = (row["id"].as_str(), row["text"].as_str()) else {
            continue;
        };
        if id.is_empty() || text.trim().is_empty() {
            continue;
        }
        let mut message = zuse_doc::QueuedMessage::new(id.to_owned(), text, device);
        if let Some(at) = row["issuedAt"].as_i64() {
            message.issued_at = at;
        }
        rows.push(message);
    }
    rows.extend(carried);
    let paused = !interrupted && (conversation["queuePaused"] == true || carried_paused);
    (rows, paused)
}

/// The text a carried message queues with here. A message of files only
/// names them, as queued rows always have text.
fn carried_text(message: &api::CarriedMessage, names: &[String]) -> String {
    if !message.text.trim().is_empty() {
        return message.text.clone();
    }
    names
        .iter()
        .map(|name| format!("[Attachment: {name}]"))
        .collect::<Vec<_>>()
        .join("\n")
}

impl EngineRpc {
    pub(super) async fn move_cloud_chat(
        &self,
        mut params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        if let Some(object) = params.as_object_mut() {
            object.remove("targetDeviceId");
        }
        let request: MoveCloudChatRequest = parse_params(params)?;
        uuid::Uuid::parse_str(&request.request_id)
            .map_err(|_| RpcError::BadParams("Invalid handoff request ID".into()))?;
        if !self.doc_host.native_provider_import_allowed() {
            return Err(RpcError::Failed(
                "A cloud computer can't receive a handoff.".into(),
            ));
        }
        if let Some(existing) = moves()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&request.request_id)
            .cloned()
        {
            return Ok(RpcReply::Stream(progress_stream(existing)));
        }
        let auth = crate::cloud::identity::CloudIdentity::workspace(self.auth()?.clone())
            .with_account(self.account.clone());
        let server = transfer::Api::new(
            auth,
            &request.expected_account_id,
            request.expected_organization_id.as_deref(),
            &request.workspace_id,
        )
        .map_err(failed)?;
        let destination = Destination {
            root: transfer::folders_root().map_err(failed)?,
            stores: crate::handoff_sessions::Stores::from_env(),
        };
        let (sender, receiver) =
            tokio::sync::watch::channel(MoveProgress::at(MoveStage::Preparing));
        moves()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(request.request_id.clone(), receiver.clone());
        let this = self.clone();
        tokio::spawn(async move {
            let id = request.request_id.clone();
            let _ = this
                .run_cloud_move(&server, &destination, &request, &sender)
                .await;
            // Later requests with this id start over (a finished move
            // returns its result again from the server's record).
            tokio::time::sleep(Duration::from_secs(60)).await;
            moves()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&id);
        });
        Ok(RpcReply::Stream(progress_stream(receiver)))
    }

    pub(super) async fn cloud_handoff_status(
        &self,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        let request: zuse_protocol::handoff::CloudHandoffStatusRequest = parse_params(params)?;
        let auth = crate::cloud::identity::CloudIdentity::workspace(self.auth()?.clone())
            .with_account(self.account.clone());
        let server = transfer::Api::new(
            auth,
            &request.expected_account_id,
            request.expected_organization_id.as_deref(),
            &request.workspace_id,
        )
        .map_err(failed)?;
        let latest = server.latest(&request.session_id).await.map_err(failed)?;
        RpcReply::value(&latest)
    }

    /// Run one move and report every step on `progress`. The last value is
    /// `done` or `failed`; a failure is also recorded on the handoff, which
    /// leaves the chat on its cloud computer.
    pub(crate) async fn run_cloud_move(
        &self,
        server: &dyn Server,
        destination: &Destination,
        request: &MoveCloudChatRequest,
        progress: &tokio::sync::watch::Sender<MoveProgress>,
    ) -> MoveProgress {
        let mut handoff_id = None;
        let result = self
            .cloud_move_steps(server, destination, request, progress, &mut handoff_id)
            .await;
        let last = match result {
            Ok(done) => done,
            Err(error) => {
                let reason = error.to_string();
                tracing::warn!(reason = %reason, "Cloud chat handoff failed");
                if let Some(handoff) = &handoff_id
                    && let Err(error) = server.fail(handoff, &reason).await
                {
                    tracing::warn!(error = %error, "Handoff failure not recorded");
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

    async fn cloud_move_steps(
        &self,
        server: &dyn Server,
        destination: &Destination,
        request: &MoveCloudChatRequest,
        progress: &tokio::sync::watch::Sender<MoveProgress>,
        handoff_id: &mut Option<String>,
    ) -> anyhow::Result<MoveProgress> {
        let started = Instant::now();
        let device = self.doc_host.device_id().to_owned();
        let step = |stage: MoveStage, handoff: &str| {
            progress.send_replace(MoveProgress {
                handoff_id: Some(handoff.to_owned()),
                ..MoveProgress::at(stage)
            });
        };
        let mut handoff = server
            .create(&api::Create {
                session_id: request.session_id.clone(),
                destination_device_id: device.clone(),
                destination_name: request.destination_name.clone(),
                idempotency_key: request.request_id.clone(),
                capabilities: vec![api::CARRY_QUEUE_CAPABILITY.into()],
            })
            .await?;
        anyhow::ensure!(
            handoff.destination_device_id == device,
            "This handoff belongs to another device."
        );
        let id = handoff.handoff_id.clone();
        step(MoveStage::Preparing, &id);
        if handoff.state != State::Failed {
            *handoff_id = Some(id.clone());
        }
        let chat_id = moved_chat_id(&id);
        if handoff.state == State::Preparing {
            // The export starts first, so the computer sees whether a turn
            // was running before the interrupt stops it (the destination then
            // continues that turn). The fence admits only interrupts now; the
            // computer waits for the turn to stop before it captures.
            server.export(&handoff).await?;
            if let Err(error) = server.interrupt(&handoff.session_id).await {
                tracing::info!(error = %error, "Handoff interrupt not admitted");
            }
        }
        let mut uploading_at = None;
        let deadline = Instant::now() + UPLOAD_WAIT;
        loop {
            match handoff.state {
                State::Preparing => {}
                State::Uploading => {
                    if uploading_at.is_none() {
                        uploading_at = Some(Instant::now());
                        step(MoveStage::Uploading, &id);
                    }
                }
                State::Uploaded | State::Restoring => break,
                State::Completed => {
                    // Finished earlier; the chat is already here.
                    let local = handoff.local_chat_id.clone().unwrap_or(chat_id.clone());
                    let chat = self.workspace.chat(&local)?;
                    return Ok(MoveProgress {
                        handoff_id: Some(id),
                        chat_id: Some(local),
                        space_id: chat.as_ref().and_then(|c| c.space_id.clone()),
                        path: chat.and_then(|c| c.cwd),
                        ..MoveProgress::at(MoveStage::Done)
                    });
                }
                State::Failed => {
                    *handoff_id = None;
                    anyhow::bail!(
                        "{}",
                        handoff.error.clone().unwrap_or_else(|| {
                            "The cloud computer couldn't hand off this chat.".into()
                        })
                    );
                }
            }
            anyhow::ensure!(
                Instant::now() < deadline,
                "The cloud computer took too long to prepare the chat."
            );
            tokio::time::sleep(POLL).await;
            handoff = server.get(&id).await?;
        }
        let uploaded_at = Instant::now();
        let prepare_ms = uploading_at
            .unwrap_or(uploaded_at)
            .duration_since(started)
            .as_millis() as u64;
        let upload_ms = uploading_at
            .map(|at| uploaded_at.duration_since(at).as_millis() as u64)
            .unwrap_or_default();
        step(MoveStage::Restoring, &id);
        let claimed = server.claim(&id, &device).await?;
        let downloads = self.repos.data_dir().join("handoff-downloads");
        std::fs::create_dir_all(&downloads)?;
        let file = downloads.join(format!("{chat_id}.zip"));
        let downloading = Instant::now();
        let downloaded = transfer::download(&claimed.links, &file).await;
        let download_ms = downloading.elapsed().as_millis() as u64;
        if let Err(error) = downloaded {
            let _ = std::fs::remove_file(&file);
            return Err(error);
        }
        // Before anything lands here: a file that can't be read fails the
        // handoff, which puts the messages back in the server's queue.
        let carried = self
            .carried_rows(server, &id, &claimed.carried, &device)
            .await
            .inspect_err(|_| {
                let _ = std::fs::remove_file(&file);
            })?;
        let restoring = Instant::now();
        let (repository, url) = server.repository().await?;
        let clones: Vec<PathBuf> = self
            .workspace
            .read_spaces()?
            .into_iter()
            .filter(|space| space.device_id == device)
            .map(|space| PathBuf::from(space.path))
            .collect();
        let sha256 = claimed.links.sha256.clone();
        let root = destination.root.clone();
        let (opened, folder, restored) = {
            let (repository, chat_id, clones, file) = (
                repository.clone(),
                chat_id.clone(),
                clones.clone(),
                file.clone(),
            );
            tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
                let scratch = file.with_extension("open");
                let opened = zuse_handoff::v2::open(&file, &sha256, &scratch);
                let _ = std::fs::remove_file(&file);
                let opened = opened?;
                let (folder, _made) = transfer::prepare_folder(
                    &root,
                    &repository,
                    url.as_deref(),
                    &chat_id,
                    &clones,
                    opened.manifest.base.as_deref(),
                )?;
                match zuse_handoff::v2::restore(&opened, &folder) {
                    Ok(restored) => Ok((opened, folder, restored)),
                    Err(error) => {
                        let _ = crate::cloud::checkout_sync::repo::remove_folder(&folder);
                        Err(error)
                    }
                }
            })
            .await??
        };
        let restore_ms = restoring.elapsed().as_millis() as u64;
        step(MoveStage::Starting, &id);
        let space_id = self
            .adopt_moved_chat(
                &chat_id,
                &opened,
                &folder,
                &restored,
                &repository,
                &clones,
                destination,
                &request.destination_name,
            )
            .await?;
        let note = transfer::what_moved(
            &opened.manifest,
            &folder,
            &restored,
            &request.destination_name,
        );
        self.sessions.set_handoff_note(&chat_id, &note)?;
        let (rows, paused) = moved_queue(
            &opened.manifest.conversation,
            carried,
            claimed.queue_paused,
            &chat_id,
            &device,
        );
        if !rows.is_empty() {
            self.doc_host.queue_moved_rows(&chat_id, &rows)?;
        }
        server.complete(&id, &device, &chat_id).await?;
        if !rows.is_empty() {
            self.doc_host.release_moved_queue(&chat_id, paused)?;
        }
        let timings = MoveTimings {
            prepare_ms,
            upload_ms,
            download_ms,
            restore_ms,
            total_ms: started.elapsed().as_millis() as u64,
            size_bytes: claimed.links.size_bytes,
        };
        tracing::info!(handoff = %id, ?timings, "Cloud chat moved here");
        self.note_moved_back(&request.workspace_id, &request.session_id, &chat_id);
        Ok(MoveProgress {
            handoff_id: Some(id),
            chat_id: Some(chat_id),
            space_id: Some(space_id),
            path: Some(restored.cwd.to_string_lossy().into_owned()),
            timings: Some(timings),
            ..MoveProgress::at(MoveStage::Done)
        })
    }

    /// The server-queued messages a handoff carried, as queue rows here, in
    /// order. Their files are read the way the app reads them back and kept
    /// with this computer's uploads.
    pub(crate) async fn carried_rows(
        &self,
        server: &dyn Server,
        handoff: &str,
        carried: &[api::CarriedMessage],
        device: &str,
    ) -> anyhow::Result<Vec<zuse_doc::QueuedMessage>> {
        use base64::Engine as _;
        let mut rows = Vec::with_capacity(carried.len());
        for message in carried {
            let mut paths = Vec::new();
            let mut names = Vec::new();
            for asset in &message.attachments {
                let reference = crate::cloud::task_commands::asset_ref(asset)?;
                let (_, bytes) = server.read_file(&reference).await?;
                paths.push(self.uploads.import_cloud_asset(asset, &bytes)?);
                names.push(asset.original_name.clone());
            }
            for path in &message.computer_files {
                let (name, bytes) = server.read_file(path).await?;
                let name = if name.trim().is_empty() {
                    Path::new(path)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "file".into())
                } else {
                    name
                };
                let asset = zuse_protocol::cloud_assets::Asset {
                    asset_id: format!("{handoff}:{}:{path}", message.queue_id),
                    mime_type: zuse_protocol::cloud_assets::mime_for_name(&name).into(),
                    original_name: name.clone(),
                    size_bytes: bytes.len(),
                    sha256: base64::engine::general_purpose::URL_SAFE_NO_PAD
                        .encode(sha2::Sha256::digest(&bytes)),
                };
                paths.push(self.uploads.import_cloud_asset(&asset, &bytes)?);
                names.push(name);
            }
            let text = carried_text(message, &names);
            if text.trim().is_empty() || message.message_id.is_empty() {
                continue;
            }
            let mut row = zuse_doc::QueuedMessage::new(message.message_id.clone(), text, device);
            row.attachments = paths;
            row.hold_for_turn_end = message.hold_for_turn_end;
            if message.queued_at > 0 {
                row.issued_at = message.queued_at;
            }
            rows.push(row);
        }
        Ok(rows)
    }

    /// Make the moved transcript a chat here, in the project of the user's
    /// clone of the repository when there is one. Its agent CLI's session
    /// continues when that CLI's log moved with it; otherwise the next turn
    /// starts a fresh session seeded from the transcript.
    #[allow(clippy::too_many_arguments)]
    async fn adopt_moved_chat(
        &self,
        chat_id: &str,
        opened: &zuse_handoff::v2::Opened,
        folder: &Path,
        restored: &zuse_handoff::v2::Restored,
        repository: &str,
        clones: &[PathBuf],
        destination: &Destination,
        destination_name: &str,
    ) -> anyhow::Result<String> {
        let conversation = &opened.manifest.conversation;
        let device = self.doc_host.device_id().to_owned();
        let messages =
            self.import_moved_transcript(chat_id, conversation, destination_name, true)?;

        let spaces = self.workspace.read_spaces()?;
        let project = spaces.iter().find(|space| {
            space.device_id == device
                && clones.iter().any(|c| c == Path::new(&space.path))
                && crate::cloud::checkout_sync::repo::remote(Path::new(&space.path))
                    .map(|remote| crate::cloud::checkout_sync::normalize(&remote))
                    .as_deref()
                    == Some(repository)
        });
        let space_id = match project {
            Some(space) => space.id.clone(),
            None => {
                let path = folder.to_string_lossy().into_owned();
                let id = format!(
                    "handoff-project-{:x}",
                    sha2::Sha256::digest(format!("{device}\0{path}"))
                );
                let name = repository.rsplit('/').next().map(str::to_owned);
                self.workspace
                    .create_space(&id, &device, &path, name, true)?;
                self.repos.add(&path).await?;
                id
            }
        };
        let cwd = restored.cwd.to_string_lossy().into_owned();
        let mut config: Option<ChatConfig> =
            serde_json::from_value(conversation["config"].clone()).unwrap_or(None);
        // A cloud account is not one of this computer's.
        if let Some(config) = &mut config
            && zuse_protocol::cloud_account(&config.model_options).is_some()
        {
            config
                .model_options
                .remove(zuse_protocol::AGENT_ACCOUNT_OPTION);
        }
        self.workspace.create_chat(
            chat_id,
            Some(&space_id),
            Some(&device),
            config.clone(),
            Some(cwd.clone()),
        )?;
        self.finish_moved_import(
            chat_id,
            opened,
            folder,
            &cwd,
            config.map(|c| c.harness),
            &messages,
            &destination.stores,
        )
        .await?;
        Ok(space_id)
    }

    /// Put a moved transcript into `chat_id` here, with the full tool
    /// results that moved saved under this chat. Messages it already has
    /// stay as they are, so a retried import adds nothing twice.
    /// Import the moved transcript into `chat_id`, then the seam saying
    /// where it moved (`destination`, `back` for a device), once.
    pub(crate) fn import_moved_transcript(
        &self,
        chat_id: &str,
        conversation: &serde_json::Value,
        destination: &str,
        back: bool,
    ) -> anyhow::Result<Vec<zuse_doc::SessionMessageEntry>> {
        let device = self.doc_host.device_id().to_owned();
        let mut messages: Vec<zuse_doc::SessionMessageEntry> =
            serde_json::from_value(conversation["messages"].clone())?;
        let outputs: BTreeMap<String, String> =
            serde_json::from_value(conversation["toolOutputs"].clone()).unwrap_or_default();
        let mut blobs = Vec::new();
        let mut moved_ref = |reference: &mut Option<String>| {
            let Some(old) = reference.take() else {
                return;
            };
            let (Some(text), Some((_, rest))) = (outputs.get(&old), old.split_once('/')) else {
                return;
            };
            let new = format!("{chat_id}/{rest}");
            blobs.push((new.clone(), text.clone()));
            *reference = Some(new);
        };
        for message in &mut messages {
            message.device_id = device.clone();
            for part in &mut message.parts {
                if let MessagePart::Tool {
                    output_ref,
                    diff_ref,
                    ..
                } = part
                {
                    moved_ref(output_ref);
                    moved_ref(diff_ref);
                }
            }
        }
        self.doc_host.save_moved_tool_blobs(chat_id, &blobs)?;
        let handle = self.doc_host.open_local(chat_id)?;
        handle.import_transcript(|| -> Result<(), zuse_doc::DocError> {
            let existing: std::collections::HashSet<_> = handle
                .doc()
                .read_entries()?
                .into_iter()
                .map(|message| message.id)
                .collect();
            for message in &messages {
                if !existing.contains(&message.id) {
                    handle.doc().push_message(message)?;
                }
            }
            // The seam: everything above ran on the computer it came from.
            // Its own entry (system role, complete), like a fork's.
            let seam = format!("moved:{chat_id}");
            if !existing.contains(&seam) {
                handle.doc().push_message(&zuse_doc::SessionMessageEntry {
                    duration_ms: None,
                    id: seam.clone(),
                    role: zuse_doc::MessageRole::System,
                    parts: vec![MessagePart::Moved {
                        id: seam,
                        destination: destination.to_owned(),
                        back,
                    }],
                    created_at: chrono::Utc::now().timestamp_millis(),
                    device_id: device.clone(),
                    status: Some(zuse_doc::MessageStatus::Complete),
                    continuation_of: None,
                })?;
            }
            Ok(())
        })?;
        self.doc_host.flush_chat_checked(&handle)?;
        Ok(messages)
    }

    /// Finish a moved chat here: its title, last message, and its agent
    /// CLI's own session when `harness` (the chat's agent here) is the one
    /// that wrote the moved log. Paths under the source checkout in that
    /// log now point under `folder`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn finish_moved_import(
        &self,
        chat_id: &str,
        opened: &zuse_handoff::v2::Opened,
        folder: &Path,
        cwd: &str,
        harness_here: Option<HarnessId>,
        messages: &[zuse_doc::SessionMessageEntry],
        stores: &crate::handoff_sessions::Stores,
    ) -> anyhow::Result<()> {
        let manifest = &opened.manifest;
        let conversation = &manifest.conversation;
        let mut harness_session = None;
        let moved = &conversation["harnessSession"];
        if let (Some(session), Some(file_name), Some(from)) = (
            moved["sessionId"].as_str(),
            moved["fileName"].as_str(),
            moved["cwd"].as_str(),
        ) && let Ok(harness) = serde_json::from_value::<HarnessId>(moved["harness"].clone())
            && harness_here == Some(harness)
            && let Some(log) = opened.attachment(super::handoff::HARNESS_LOG)?
        {
            let root = folder.to_string_lossy();
            let to = match Path::new(from).strip_prefix(&manifest.source_root) {
                Ok(rest) if rest.as_os_str().is_empty() => root.to_string(),
                Ok(rest) => folder.join(rest).to_string_lossy().into_owned(),
                Err(_) => cwd.to_owned(),
            };
            let log = crate::handoff_sessions::rewrite(&log, &manifest.source_root, &root);
            let log = crate::handoff_sessions::rewrite(&log, from, &to);
            match crate::handoff_sessions::install(
                stores, harness, session, file_name, &log, &to, &to,
            ) {
                Ok(_) => harness_session = Some((session.to_owned(), to, harness)),
                Err(error) => {
                    tracing::info!(error = %error, "Agent session stays behind; the transcript seeds a new one")
                }
            }
        }
        let preview = messages
            .iter()
            .rev()
            .find_map(|message| {
                message.parts.iter().find_map(|part| match part {
                    MessagePart::Text { text, .. } if !text.trim().is_empty() => {
                        Some(text.chars().take(200).collect::<String>())
                    }
                    _ => None,
                })
            })
            .unwrap_or_default();
        let updated_at = messages
            .last()
            .map(|message| message.created_at)
            .filter(|at| *at > 0)
            .unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
        self.workspace.finish_moved_chat(
            chat_id,
            conversation["title"].as_str(),
            harness_session
                .as_ref()
                .map(|(session, cwd, harness)| (session.as_str(), cwd.as_str(), *harness)),
            &preview,
            updated_at,
        )?;
        self.doc_host.stamp_source_context(chat_id, cwd).await;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
