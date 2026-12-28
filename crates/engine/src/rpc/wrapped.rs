//! Wrapped: this computer's year, and the story of all of them.
use super::*;
use zuse_protocol::wrapped::{StoryRequest, YearRequest};

impl EngineRpc {
    pub(super) async fn wrapped_year(&self, request: YearRequest) -> Result<RpcReply, RpcError> {
        let usage = self.usage.as_ref().ok_or_else(|| {
            RpcError::Failed("Recorded usage is unavailable on this host.".into())
        })?;
        let data = usage.recorded().await?;
        let chats = self.workspace.read_chats().map_err(usage::usage_error)?;
        let device = self.doc_host.device_id();
        let own = |id: &str| {
            chats
                .iter()
                .any(|chat| chat.id == id && chat.device_id == device)
        };
        let agents = self
            .registry
            .descriptors()
            .into_iter()
            .filter_map(|agent| {
                let id = serde_json::to_value(agent.id).ok()?;
                Some((id.as_str()?.to_owned(), agent.name))
            })
            .collect();
        let (interns, bindings) = match &self.interns {
            Some(interns) => (
                interns.list().map_err(usage::usage_error)?,
                interns.attention_bindings().map_err(usage::usage_error)?,
            ),
            None => Default::default(),
        };
        let intern_chats = bindings
            .into_iter()
            .map(|binding| (binding.chat_id, binding.intern_id))
            .collect();
        // The cloud knows pull requests of every computer; each tells its own.
        let mut pull_requests = self
            .pull_request_links
            .as_ref()
            .map(|links| links.owned(None))
            .unwrap_or_default();
        pull_requests.retain(|pr| pr.chat_id().is_some_and(own));
        let year = zuse_wrapped::year(
            &request,
            zuse_wrapped::Sources {
                data: &data,
                agents: &agents,
                intern_chats: &intern_chats,
                interns: &interns,
                pull_requests: &pull_requests,
            },
        )
        .map_err(RpcError::BadParams)?;
        RpcReply::value(&year)
    }

    /// Drawing the picture takes a moment, so it keeps off the async workers.
    pub(super) async fn wrapped_story(&self, request: StoryRequest) -> Result<RpcReply, RpcError> {
        let story = tokio::task::spawn_blocking(move || zuse_wrapped::tell(&request))
            .await
            .map_err(usage::usage_error)?;
        RpcReply::value(&story)
    }
}
