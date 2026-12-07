//! Device-scoped rendering sessions for persisted transcript visuals.
use super::*;
use zuse_protocol::visual_session as wire;
impl EngineRpc {
    pub(super) async fn visual_rpc(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        if params["targetDeviceId"].as_str() != Some(self.engine_info.device_id.as_str()) {
            return Err(RpcError::BadParams(
                "Visual execution host does not match.".into(),
            ));
        }
        let failed = |error: crate::EngineError| RpcError::Failed(error.to_string());
        match method {
            methods::OPEN_VISUAL => {
                let p: wire::Open = parse_params(params)?;
                let chat = self
                    .workspace
                    .chat(&p.chat_id)
                    .map_err(failed)?
                    .ok_or_else(|| RpcError::Failed("Chat not found".into()))?;
                if chat.device_id != self.engine_info.device_id {
                    return Err(RpcError::BadParams(
                        "Visual belongs to another computer.".into(),
                    ));
                }
                let doc = self.doc_host.open(&p.chat_id).map_err(failed)?;
                let entries = doc
                    .doc()
                    .read_entries()
                    .map_err(|error| RpcError::Failed(error.to_string()))?;
                let found=entries.iter().any(|entry|entry.parts.iter().any(|part|matches!(part,zuse_model::MessagePart::Visual{id,..} if id==&p.visual_id)));
                if !found {
                    return Err(RpcError::Failed(
                        "Visual not found in this conversation.".into(),
                    ));
                }
                let uploads = self.uploads.clone();
                let id = p.visual_id;
                let (script, assets) = tokio::task::spawn_blocking({
                    let id = id.clone();
                    move || uploads.load_visual(&id)
                })
                .await
                .map_err(|_| RpcError::Failed("Visual could not be loaded.".into()))?
                .map_err(failed)?;
                Ok(RpcReply::Stream(self.visuals.open(script, id, assets)?))
            }
            methods::CONTROL_VISUAL => {
                RpcReply::value(&self.visuals.control(parse_params(params)?).await?)
            }
            methods::DRAW_VISUAL => {
                RpcReply::value(&self.visuals.draw(parse_params(params)?).await?)
            }
            _ => unreachable!(),
        }
    }
}
