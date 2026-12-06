//! Transport portable checkpoints without bypassing cloud command admission.
use super::*;
use sha2::{Digest, Sha256};
use zuse_protocol::handoff as wire;

/// Full tool results ride inside the checkpoint so the transcript keeps its
/// "show full output" history; this bounds them before capture adds files.
const MAX_TOOL_OUTPUT_BYTES: usize = zuse_handoff::MAX_BYTES;
const TOOL_OUTPUT_PAGE: usize = 64 * 1024;
/// Full tool results a move to a device carries, within its 200 MB archive.
const MAX_MOVED_TOOL_OUTPUT_BYTES: usize = 64 * 1024 * 1024;
/// The archive name of an agent CLI's session log.
pub const HARNESS_LOG: &str = "harness-session.jsonl";

/// A chat captured for a move to a device (checkpoint format 2).
pub struct ChatCapture {
    pub checkpoint: zuse_handoff::v2::Checkpoint,
    pub capture_ms: u64,
}

/// Why a chat cannot be captured yet; the caller may retry after the
/// running turn has stopped.
pub const CHAT_RUNNING: &str = "cloud_handoff_chat_running";

impl EngineRpc {
    /// Make transcript entries portable, or explain why they are not yet.
    /// Resolves historical input requests and returns the full tool results
    /// their sidecar references name, keyed by reference.
    fn portable_history(
        &self,
        messages: &mut [zuse_doc::SessionMessageEntry],
    ) -> Result<std::collections::BTreeMap<String, String>, RpcError> {
        self.portable_history_with(messages, false)
    }

    /// `lenient` (a move to a device): the whole transcript always moves.
    /// Images and visuals stay as a named placeholder, subagent chips lose
    /// their link, and tool results this computer no longer has are omitted.
    fn portable_history_with(
        &self,
        messages: &mut [zuse_doc::SessionMessageEntry],
        lenient: bool,
    ) -> Result<std::collections::BTreeMap<String, String>, RpcError> {
        let refuse = |message: &str| Err(RpcError::Failed(message.to_owned()));
        let mut references = std::collections::BTreeSet::new();
        for entry in messages.iter_mut() {
            let user = entry.role == zuse_doc::MessageRole::User;
            for part in &mut entry.parts {
                if lenient {
                    match part {
                        MessagePart::Image { id, name, .. } => {
                            *part = MessagePart::Text {
                                id: id.clone(),
                                text: format!("[Image: {name}]"),
                            };
                            continue;
                        }
                        MessagePart::Visual { id, title, .. } => {
                            *part = MessagePart::Text {
                                id: id.clone(),
                                text: format!("[Visual: {title}]"),
                            };
                            continue;
                        }
                        MessagePart::Tool {
                            subagent_ref,
                            subagent_status,
                            subagent_tail,
                            ..
                        } => {
                            *subagent_ref = None;
                            *subagent_status = None;
                            *subagent_tail = None;
                        }
                        _ => {}
                    }
                }
                match part {
                    MessagePart::Input { resolved, .. } => *resolved = true,
                    // Attached images and files ride the prompt as paths on
                    // this computer; the checkpoint does not carry their bytes.
                    MessagePart::Text { text, .. }
                        if !lenient
                            && user
                            && text.contains(crate::doc_host::ATTACHMENT_PROMPT_HEADER) =>
                    {
                        return refuse(
                            "Checkpoint handoff does not support chats with attached images or files yet.",
                        );
                    }
                    // References to uploads/visuals on this host are not portable.
                    MessagePart::Image { .. } | MessagePart::Visual { .. } => {
                        return refuse(
                            "Checkpoint handoff does not support image or visual attachments yet.",
                        );
                    }
                    MessagePart::Tool {
                        subagent_ref: Some(_),
                        ..
                    } => {
                        return refuse(
                            "Checkpoint handoff does not support chats with subagents yet.",
                        );
                    }
                    MessagePart::Tool {
                        output_ref,
                        diff_ref,
                        ..
                    } => {
                        references.extend(output_ref.iter().chain(diff_ref.iter()).cloned());
                    }
                    _ => {}
                }
            }
        }
        let mut outputs = std::collections::BTreeMap::new();
        let mut total = 0usize;
        let limit = if lenient {
            MAX_MOVED_TOOL_OUTPUT_BYTES
        } else {
            MAX_TOOL_OUTPUT_BYTES
        };
        'references: for reference in references {
            let mut text = String::new();
            loop {
                let page = self
                    .doc_host
                    .read_local_tool_blob_page(&reference, text.len(), TOOL_OUTPUT_PAGE)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
                let Some(page) = page else {
                    if lenient {
                        continue 'references;
                    }
                    return refuse(
                        "Some tool results in this chat are not saved on this computer, so it can't be prepared for handoff.",
                    );
                };
                total = total.saturating_add(page.text.len());
                if total > limit {
                    if lenient {
                        // The one-line summaries stay in the transcript.
                        break 'references;
                    }
                    return refuse(
                        "Chat history and project changes exceed the 20 MB handoff limit",
                    );
                }
                text.push_str(&page.text);
                if page.done {
                    break;
                }
                if page.next_offset != text.len() || page.text.is_empty() {
                    return refuse(
                        "A saved tool result in this chat could not be read. Try again.",
                    );
                }
            }
            outputs.insert(reference, text);
        }
        Ok(outputs)
    }

    /// Capture `chat_id` for a move to a device: its checkout (format 2), its
    /// whole transcript, and its agent CLI's session log when that CLI can
    /// resume it elsewhere. Refuses while any chat on this computer runs,
    /// since they share the checkout.
    pub async fn capture_chat_handoff(&self, chat_id: &str) -> Result<ChatCapture, RpcError> {
        let started = std::time::Instant::now();
        let guard = self.sessions.archive_exclusive().await;
        let failed = |e: crate::EngineError| RpcError::Failed(e.to_string());
        let chat = self
            .workspace
            .chat(chat_id)
            .map_err(failed)?
            .ok_or_else(|| RpcError::Failed("The chat to move is missing.".into()))?;
        if chat.device_id != self.doc_host.device_id() || chat.archived {
            return Err(RpcError::Failed(
                "Move an active chat from the computer it runs on.".into(),
            ));
        }
        if self.sessions.any_active() || self.sessions.holds_background_work(&chat.id) {
            return Err(RpcError::Failed(CHAT_RUNNING.into()));
        }
        let doc = self.doc_host.open(&chat.id).map_err(failed)?;
        if !doc
            .doc()
            .read_queue()
            .map_err(|e| RpcError::Failed(e.to_string()))?
            .is_empty()
        {
            return Err(RpcError::Failed(
                "Send or remove queued messages before moving this chat.".into(),
            ));
        }
        let mut messages = doc
            .doc()
            .read_entries()
            .map_err(|e| RpcError::Failed(e.to_string()))?;
        let tool_outputs = self.portable_history_with(&mut messages, true)?;
        let cwd = chat
            .cwd
            .clone()
            .ok_or_else(|| RpcError::Failed("This chat has no working folder.".into()))?;
        let mut attachments = Vec::new();
        let mut harness_session = serde_json::Value::Null;
        if let Some(session) = chat.harness_session_id.clone().filter(|s| !s.is_empty()) {
            let session_cwd = chat
                .harness_session_cwd
                .clone()
                .filter(|c| !c.is_empty())
                .unwrap_or_else(|| cwd.clone());
            let harness = self
                .workspace
                .chat_harness_session_owner(&chat.id, &session)
                .or(chat.config.as_ref().map(|c| c.harness));
            if let Some(harness) = harness.filter(|h| crate::handoff_sessions::supported(*h)) {
                let stores = crate::handoff_sessions::Stores::from_env();
                if let Some(file) =
                    crate::handoff_sessions::locate(&stores, harness, &session, &session_cwd)
                    && let Ok(bytes) = std::fs::read(&file)
                {
                    attachments.push(zuse_handoff::v2::Attachment {
                        name: HARNESS_LOG.into(),
                        bytes,
                    });
                    harness_session = serde_json::json!({
                        "harness": harness,
                        "sessionId": session,
                        "cwd": session_cwd,
                        "fileName": file.file_name().map(|n| n.to_string_lossy().into_owned()),
                    });
                }
            }
        }
        let conversation = serde_json::json!({
            "version": 2,
            "sourceChatId": chat.id,
            "title": chat.title,
            "config": chat.config,
            "messages": messages,
            "toolOutputs": tool_outputs,
            "harnessSession": harness_session,
        });
        tokio::task::spawn_blocking(move || {
            let _guard = guard;
            let checkpoint =
                zuse_handoff::v2::capture(std::path::Path::new(&cwd), conversation, attachments)
                    .map_err(|e| RpcError::Failed(e.to_string()))?;
            Ok(ChatCapture {
                checkpoint,
                capture_ms: started.elapsed().as_millis() as u64,
            })
        })
        .await
        .map_err(|_| RpcError::Failed("Checkpoint capture worker failed.".into()))?
    }

    pub(super) async fn task_checkpoint(
        &self,
        method: &str,
        mut params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        if let Some(object) = params.as_object_mut() {
            object.remove("targetDeviceId");
        }
        let this = self.clone();
        let exporting = method == wire::EXPORT;
        // The owned worker retains its admission guard even when the RPC
        // connection disappears. A cancelled waiter must not release a capture
        // barrier while the blocking Git worker is still reading files.
        tokio::spawn(async move {
            if exporting {
                let request: wire::ExportRequest = parse_params(params)?;
                let guard = this.sessions.archive_exclusive().await;
                let failed = |e: crate::EngineError| RpcError::Failed(e.to_string());
                let chat = this.workspace.chat(&request.chat_id).map_err(failed)?
                    .ok_or_else(|| RpcError::Failed("The source conversation is missing.".into()))?;
                if chat.device_id != this.doc_host.device_id() || chat.archived {
                    return Err(RpcError::Failed("Export an active conversation on its owning computer.".into()));
                }
                if this.sessions.any_active() || this.sessions.holds_background_work(&chat.id) {
                    return Err(RpcError::Failed("Wait until no chat on this computer is running, then prepare the handoff again.".into()));
                }
                let doc = this.doc_host.open(&chat.id).map_err(failed)?;
                if !doc.doc().read_queue().map_err(|e| RpcError::Failed(e.to_string()))?.is_empty() {
                    return Err(RpcError::Failed("Send or remove queued messages before exporting a checkpoint.".into()));
                }
                let mut messages = doc.doc().read_entries().map_err(|e| RpcError::Failed(e.to_string()))?;
                let tool_outputs = this.portable_history(&mut messages)?;
                let cwd = chat.cwd.clone().ok_or_else(|| RpcError::Failed("This conversation has no working directory.".into()))?;
                let conversation = serde_json::json!({"version":1,"sourceChatId":chat.id,"title":chat.title,"config":chat.config,"messages":messages,"toolOutputs":tool_outputs});
                tokio::task::spawn_blocking(move || {
                    let _guard = guard;
                    let checkpoint = zuse_handoff::capture(std::path::Path::new(&cwd), conversation)
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                    let size_bytes = checkpoint.bytes.len();
                    let asset = zuse_protocol::cloud_assets::Asset {
                        asset_id: checkpoint.sha256.clone(),
                        mime_type: "application/zip".into(),
                        original_name: "task-checkpoint.zip".into(),
                        size_bytes,
                        sha256: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(&checkpoint.bytes)),
                    };
                    let path = this.uploads.import_cloud_asset(&asset, &checkpoint.bytes)
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                    RpcReply::value(&wire::Exported { path, sha256: checkpoint.sha256, size_bytes })
                }).await.map_err(|_| RpcError::Failed("Checkpoint capture worker failed.".into()))?
            } else {
                let request: wire::StageRequest = parse_params(params)?;
                tokio::task::spawn_blocking(move || {
                    let mut bytes = Vec::new();
                    let mut offset = 0;
                    loop {
                        let chunk = this.uploads.read_chunk(&request.upload_path, offset, &[])
                            .map_err(|e| RpcError::Failed(e.to_string()))?;
                        let data = base64::engine::general_purpose::STANDARD.decode(&chunk.data)
                            .map_err(|e| RpcError::Failed(e.to_string()))?;
                        if bytes.len() + data.len() > zuse_handoff::MAX_BYTES {
                            return Err(RpcError::Failed("Task checkpoint exceeds 20 MB.".into()));
                        }
                        bytes.extend_from_slice(&data);
                        if chunk.done { break; }
                        if chunk.next_offset <= offset { return Err(RpcError::Failed("Checkpoint read did not advance.".into())); }
                        offset = chunk.next_offset;
                    }
                    let root = this.repos.data_dir().join("task-checkpoints");
                    let receipt = zuse_handoff::receive::receive(&root, &request.request_id, &bytes, &request.sha256)
                        .map_err(|e| RpcError::Failed(e.to_string()))?;
                    RpcReply::value(&wire::Staged {
                        request_id: receipt.request_id,
                        checkpoint_sha256: receipt.checkpoint_sha256,
                        destination_device_id: this.doc_host.device_id().to_owned(),
                    })
                }).await.map_err(|_| RpcError::Failed("Checkpoint receive worker failed.".into()))?
            }
        }).await.map_err(|_| RpcError::Failed("Checkpoint operation failed. Retry the same request.".into()))?
    }
}

#[cfg(test)]
mod tests;
