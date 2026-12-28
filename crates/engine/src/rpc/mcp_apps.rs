//! Open views and their calls. The view's part in the chat says what it is:
//! nothing the caller sends names a server.
use super::*;
use crate::mcp_apps::{self, Store};
use zuse_protocol::mcp_app as wire;

impl EngineRpc {
    pub(super) async fn mcp_app_rpc(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        match method {
            methods::OPEN_MCP_APP => {
                let p: wire::Open = parse_params(params)?;
                let (agent, view) = self.mcp_app(&p.chat_id, p.part_id).await?;
                let text =
                    serde_json::to_string(&view).map_err(|e| RpcError::Failed(e.to_string()))?;
                Ok(RpcReply::Stream(
                    self.mcp_app_frames(p.chat_id, agent, text),
                ))
            }
            methods::CALL_MCP_APP => {
                let p: wire::Request = parse_params(params)?;
                let (agent, view) = self.mcp_app(&p.chat_id, p.part_id).await?;
                let live = self.sessions.live_mcp(&p.chat_id, agent).ok_or_else(|| {
                    RpcError::Failed(zuse_providers::mcp::McpError::Closed.to_string())
                })?;
                let reply = mcp_apps::act(&view, live, p.action, p.approved)
                    .await
                    .map_err(|error| RpcError::Failed(error.to_string()))?;
                RpcReply::value(&reply)
            }
            _ => unreachable!(),
        }
    }

    /// The kept view behind a part of one of this computer's chats.
    async fn mcp_app(
        &self,
        chat_id: &str,
        part_id: String,
    ) -> Result<(zuse_protocol::HarnessId, zuse_mcp_apps::Snapshot), RpcError> {
        let failed = |error: crate::EngineError| RpcError::Failed(error.to_string());
        let (host, chat) = (self.doc_host.clone(), chat_id.to_owned());
        let id = part_id.clone();
        // Opening a chat that isn't in memory reads it from disk.
        let shown = tokio::task::spawn_blocking(move || {
            let entries = host.open(&chat)?.watch_messages().borrow().entries.clone();
            Ok::<_, crate::EngineError>(entries.iter().any(|entry| {
                entry.parts.iter().any(
                    |part| matches!(part, MessagePart::McpApp { id: known, .. } if *known == id),
                )
            }))
        })
        .await
        .map_err(|error| RpcError::Failed(error.to_string()))?
        .map_err(failed)?;
        if !shown {
            return Err(RpcError::Failed("This chat has no such view.".into()));
        }
        Store::new(self.uploads.dir())
            .load(&part_id)
            .await
            .map_err(failed)
    }

    /// The view in pieces, then whether its server can be reached, for as long
    /// as someone looks.
    fn mcp_app_frames(
        &self,
        chat_id: String,
        agent: zuse_protocol::HarnessId,
        text: String,
    ) -> BoxStream<'static, serde_json::Value> {
        let sessions = self.sessions.clone();
        let (frames, stream) = tokio::sync::mpsc::channel(4);
        tokio::spawn(async move {
            let send = async |frame: wire::Frame| match serde_json::to_value(frame) {
                Ok(frame) => frames.send(frame).await.is_ok(),
                Err(_) => false,
            };
            let mut rest = text.as_str();
            while !rest.is_empty() {
                let (piece, after) = rest.split_at(rest.floor_char_boundary(wire::PIECE_BYTES));
                rest = after;
                let piece = wire::Frame::Piece {
                    text: piece.to_owned(),
                    last: rest.is_empty(),
                };
                if !send(piece).await {
                    return;
                }
            }
            let mut changes = sessions.watch_sessions();
            let mut told = None;
            loop {
                changes.mark_unchanged();
                let live = sessions.live_mcp(&chat_id, agent);
                if told != Some(live.is_some()) {
                    told = Some(live.is_some());
                    let live = live.is_some();
                    if !send(wire::Frame::Live { live }).await {
                        return;
                    }
                }
                let ended = async {
                    match &live {
                        Some(live) => live.session.closed().await,
                        None => std::future::pending().await,
                    }
                };
                tokio::select! {
                    _ = ended => {}
                    changed = changes.changed() => if changed.is_err() { return },
                    _ = frames.closed() => return,
                }
            }
        });
        futures::stream::unfold(stream, |mut stream| async {
            let frame = stream.recv().await?;
            Some((frame, stream))
        })
        .boxed()
    }
}
