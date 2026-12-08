//! Desktop authority stays on the originating chat's execution host for every harness.
use super::*;
use serde_json::Value;
use zuse_harness::{
    Error, PermissionMode, ToolContext, ToolOutput,
    native_tools::{COMPUTER_USE_SERVER, validate_desktop_tool},
};

/// What the viewer's connection can do, connecting it if need be.
async fn viewer_tools(
    scope: &Arc<dyn zuse_harness::native_tools::Extensions>,
    chat: &str,
) -> Result<Value, Error> {
    let context = ToolContext {
        agent_id: format!("viewer:{chat}"),
        call_id: new_id(),
        cancel: CancellationToken::new(),
        permission_mode: PermissionMode::Default,
        read_only: false,
    };
    scope.tools(COMPUTER_USE_SERVER, None, context).await
}

impl SessionsEngine {
    pub(crate) fn desktop_registry(
        &self,
    ) -> Option<Arc<zuse_harness_extensions::live::LiveRegistry>> {
        self.inner.desktop_extensions.get().cloned()
    }

    /// Apply a changed Settings → Computer use: every chat's calls and
    /// previews end here. Warm runtimes reload their tools on next use.
    pub(crate) fn reload_desktop(&self) -> Result<(), Error> {
        let result = match self.desktop_registry() {
            Some(registry) => registry.reload(),
            None => Ok(()),
        };
        self.desktops().clear();
        result
    }

    pub(crate) fn set_desktops(&self, desktops: crate::desktop::Desktops) {
        // The sessions own these, so they must not own the sessions back.
        let sessions = Arc::downgrade(&self.inner);
        desktops.on_prepare(move |chat| {
            let (Some(inner), Ok(runtime)) =
                (sessions.upgrade(), tokio::runtime::Handle::try_current())
            else {
                return;
            };
            runtime.spawn(async move {
                // Starts the viewer's connection, which is most of what a first
                // frame waits for. Nothing is captured, and a failure is left
                // for the preview itself to report.
                let sessions = SessionsEngine { inner };
                if let Ok(scope) = sessions.desktop_viewer(&chat) {
                    let _ = viewer_tools(&scope, &chat).await;
                }
            });
        });
        let _ = self.inner.desktops.set(desktops);
    }
    pub(crate) fn desktops(&self) -> &crate::desktop::Desktops {
        self.inner.desktops.get_or_init(Default::default)
    }
    /// Viewer observation has its own CU connection, so capture cannot replace
    /// the agent's snapshot IDs or resume its paused input connection.
    fn desktop_viewer(
        &self,
        chat: &str,
    ) -> Result<Arc<dyn zuse_harness::native_tools::Extensions>, Error> {
        let registry = self
            .inner
            .desktop_extensions
            .get()
            .ok_or_else(|| Error::Tool("Computer use unavailable".into()))?;
        let policy = format!("desktop-viewer:{chat}");
        registry
            .current()
            // Desktop capture does not depend on checkout files. In particular,
            // projectless chats can still have an unmaterialized scratch cwd.
            .scope(std::env::temp_dir(), Arc::new(move || policy.clone()))
            .filter(|s| s.computer_use())
            .ok_or_else(|| {
                Error::Tool("Computer use is not configured on this execution host".into())
            })
    }
    pub(crate) async fn desktop_preview(
        &self,
        chat: &str,
        live: bool,
    ) -> Result<zuse_protocol::desktop::Preview, Error> {
        let (mut state, last) = self.desktops().current(chat);
        if !live {
            return Ok(zuse_protocol::desktop::Preview {
                streaming: false,
                state,
                frame: last.as_deref().cloned(),
                live: false,
            });
        }
        if self.inner.computer_use().is_none() {
            return Err(Error::Tool(crate::desktop::OFF.into()));
        }
        let (pid, window) = state
            .target()
            .ok_or_else(|| Error::Tool("The agent has not opened a window yet".into()))?;
        let scope = self.desktop_viewer(chat)?;
        let catalog = viewer_tools(&scope, chat).await?;
        let streaming = catalog["tools"].as_array().is_some_and(|tools| {
            tools
                .iter()
                .any(|tool| tool["name"] == "desktop_preview_frame")
        });
        let output = scope
            .call(
                COMPUTER_USE_SERVER,
                if streaming {
                    "desktop_preview_frame"
                } else {
                    "desktop_capture"
                },
                serde_json::json!({"app":pid.to_string(),"windowId":window}),
                ToolContext {
                    agent_id: format!("viewer:{chat}"),
                    call_id: new_id(),
                    cancel: CancellationToken::new(),
                    permission_mode: PermissionMode::Default,
                    read_only: false,
                },
            )
            .await?;
        let (snapshot, frame) = crate::desktop::observation(&output);
        if self.desktops().current(chat).0.target() != Some((pid, window))
            || snapshot
                .as_ref()
                .and_then(|s| s["windowId"].as_u64())
                .is_some_and(|id| id != window)
        {
            return Err(Error::Tool(
                "Watched window changed; refresh the preview".into(),
            ));
        }
        if frame.is_none() {
            return Err(Error::Tool(
                "Desktop capture returned no supported image".into(),
            ));
        }
        state.captured_at = Some(chrono::Utc::now().to_rfc3339());
        Ok(zuse_protocol::desktop::Preview {
            streaming,
            state,
            frame,
            live: true,
        })
    }
    pub(crate) fn set_desktop_extensions(
        &self,
        extensions: Arc<zuse_harness_extensions::live::LiveRegistry>,
    ) {
        let _ = self.inner.desktop_extensions.set(extensions);
    }

    /// Settings → Computer use is the user's authorization, so this never
    /// asks. It re-checks the switch, the live turn and plan mode on each call.
    pub(crate) async fn desktop_tool(
        &self,
        chat: &str,
        name: &str,
        mut input: Value,
    ) -> Result<ToolOutput, Error> {
        validate_desktop_tool(name, &mut input)?;
        let extensions = self
            .desktop_registry()
            .map(|registry| registry.current())
            .filter(|registry| registry.computer_use())
            .ok_or_else(|| Error::Tool(crate::desktop::OFF.into()))?;
        if !self.turn_in_flight(chat) {
            return Err(Error::Tool(
                "Desktop tools require an active agent turn".into(),
            ));
        }
        let (cancel, run, request) = {
            let runs = lock(&self.inner.runs);
            let handle = runs
                .get(chat)
                .filter(|h| !h.retiring.load(std::sync::atomic::Ordering::Acquire))
                .ok_or_else(|| Error::Tool("No active desktop agent run".into()))?;
            (
                handle.interrupt_token.clone(),
                handle.run_id.clone(),
                handle.runtime_config.request.clone(),
            )
        };
        if request.plan || cancel.is_cancelled() {
            return Err(Error::Tool(
                "Desktop access is unavailable in plan mode or stopped turns".into(),
            ));
        }
        let policy = format!("desktop:{chat}:{run}");
        let scope = extensions
            .scope(request.cwd.clone().into(), Arc::new(move || policy.clone()))
            .filter(|s| s.computer_use())
            .ok_or_else(|| Error::Tool(crate::desktop::OFF.into()))?;
        let scope = self.desktops().wrap(chat.into(), scope);
        let context = ToolContext {
            agent_id: chat.into(),
            call_id: new_id(),
            cancel: cancel.clone(),
            permission_mode: PermissionMode::Default,
            read_only: false,
        };
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(Error::Interrupted),
            result = scope.call(COMPUTER_USE_SERVER, name, input, context) => result,
        }
    }
}
