//! Warms the focused chat's workspace search index on its host once, when
//! the chat gains focus, so its first `@`, file-tree or cmd+K search does not
//! pay for the scan. The host evicts the index after it sits unused (15 min)
//! or for capacity; refocusing the chat warms it again. Hosts that predate
//! `WarmWorkspaceSearch` are skipped silently.

use gpui::Context;

use super::Shell;
use crate::files::client::{FilesRequestContext, WorkspaceFilesClient};
use crate::state::EngineHandle;

/// The focus last warmed, so unrelated state churn does not warm again.
pub(super) struct SearchWarm {
    chat_id: String,
    context: FilesRequestContext,
    engine: EngineHandle,
}

impl SearchWarm {
    fn is_for(&self, chat_id: &str, context: &FilesRequestContext, engine: &EngineHandle) -> bool {
        self.chat_id == chat_id && &self.context == context && self.engine.same_connection(engine)
    }
}

impl Shell {
    /// Follow the selected chat: warm its index when it gains focus.
    pub(super) fn sync_search_warm(&mut self, cx: &mut Context<Self>) {
        let (focused, engine) = {
            let state = self.state.read(cx);
            let focused = state.selected_chat.as_deref().and_then(|chat_id| {
                FilesRequestContext::for_chat(state, chat_id)
                    .map(|context| (chat_id.to_owned(), context))
            });
            (focused, state.engine().cloned())
        };
        let (Some((chat_id, context)), Some(engine)) = (focused, engine) else {
            self.search_warm = None;
            return;
        };
        if self
            .search_warm
            .as_ref()
            .is_some_and(|warm| warm.is_for(&chat_id, &context, &engine))
        {
            return;
        }
        let client = WorkspaceFilesClient::new(engine.clone(), context.clone());
        cx.spawn(async move |_, _| client.hint_search_warm().await)
            .detach();
        self.search_warm = Some(SearchWarm {
            chat_id,
            context,
            engine,
        });
    }
}
