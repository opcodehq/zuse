use super::*;
use zuse_protocol::message_search::{SearchMessagesRequest, SearchMessagesResult};
use zuse_protocol::presentation::intern_panel::intern_keeps_chat;

impl EngineRpc {
    pub(super) async fn search_messages(
        &self,
        request: SearchMessagesRequest,
    ) -> Result<RpcReply, RpcError> {
        let Some(search) = self.chat_search.clone() else {
            return RpcReply::value(&SearchMessagesResult::default());
        };
        let interns = self.interns.clone();
        // The palette lists no conversation an Intern owns.
        let shown = move || {
            let interns = interns
                .and_then(|interns| interns.list().ok())
                .unwrap_or_default();
            move |chat: &zuse_protocol::Chat| {
                !intern_keeps_chat(
                    &interns,
                    &chat.id,
                    chat.parent_chat_id.as_deref(),
                    chat.thread_id.as_deref(),
                )
            }
        };
        let result = search
            .answer(request, shown)
            .await
            .map_err(|error| RpcError::Failed(error.to_string()))?;
        RpcReply::value(&result)
    }
}
