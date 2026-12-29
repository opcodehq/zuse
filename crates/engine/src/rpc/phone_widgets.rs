//! Widgets for a phone's Home Screen: an agent saves one from its running
//! turn, phones list and delete them.
use super::*;
use zuse_protocol::phone_widgets::{DeleteWidget, SaveWidget};

impl EngineRpc {
    pub(super) fn phone_widget(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<RpcReply, RpcError> {
        let failed = |error: anyhow::Error| RpcError::Failed(format!("{error:#}"));
        let widgets = self
            .phone_widgets
            .as_ref()
            .ok_or_else(|| RpcError::Failed("Widgets are unavailable here.".into()))?;
        match method {
            methods::LIST_PHONE_WIDGETS => RpcReply::value(&widgets.list().map_err(failed)?),
            methods::DELETE_PHONE_WIDGET => {
                let request: DeleteWidget = parse_params(params)?;
                widgets.delete(&request.id).map_err(failed)?;
                RpcReply::value(&serde_json::json!({}))
            }
            methods::SAVE_PHONE_WIDGET => {
                let request: SaveWidget = parse_params(params)?;
                let chat = request.chat_id.clone();
                let no_turn = || {
                    RpcError::Failed(
                        "This chat has no running turn on this device; widgets are saved from inside a turn."
                            .into(),
                    )
                };
                if !self.sessions.has_run(&chat) {
                    return Err(no_turn());
                }
                let widget = widgets.save(request).map_err(failed)?;
                let card = AgentEvent::UiBlock {
                    id: format!("ui:{}", crate::new_id()),
                    spec: crate::phone_widgets::card(&widget).map_err(failed)?,
                };
                if !self.sessions.inject_event(&chat, card) {
                    return Err(no_turn());
                }
                RpcReply::value(&widget)
            }
            other => Err(RpcError::Failed(format!("Unknown widget method {other}."))),
        }
    }
}
