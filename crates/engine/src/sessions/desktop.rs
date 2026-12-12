//! Desktop authority stays on the originating chat's execution host for every harness.
use super::*;
use serde_json::Value;
use zuse_harness::{
    Error, PermissionMode, ToolContext, ToolOutput,
    native_tools::{COMPUTER_USE_SERVER, validate_desktop_tool},
};
use zuse_protocol::SandboxLevel;

impl SessionsEngine {
    pub(crate) fn desktop_registry(
        &self,
    ) -> Option<Arc<zuse_harness_extensions::live::LiveRegistry>> {
        self.inner.desktop_extensions.get().cloned()
    }

    pub(crate) fn set_desktops(&self, desktops: crate::desktop::Desktops) {
        let _ = self.inner.desktops.set(desktops);
    }
    pub(crate) fn desktops(&self) -> &crate::desktop::Desktops {
        self.inner.desktops.get_or_init(Default::default)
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
        if !self.desktops().access(chat).active {
            return Err(Error::Tool("Computer access is off for this chat".into()));
        }
        let app = state
            .app
            .clone()
            .ok_or_else(|| Error::Tool("The agent has not selected a desktop app yet".into()))?;
        let window = state.window_id.ok_or_else(|| {
            Error::Tool("Observe an exact window before starting live preview".into())
        })?;
        let registry = self
            .inner
            .desktop_extensions
            .get()
            .ok_or_else(|| Error::Tool("Computer use unavailable".into()))?;
        let policy = format!("desktop-viewer:{chat}");
        let scope = registry
            .current()
            // Desktop capture does not depend on checkout files. In particular,
            // projectless chats can still have an unmaterialized scratch cwd.
            .scope(std::env::temp_dir(), Arc::new(move || policy.clone()))
            .filter(|s| s.computer_use())
            .ok_or_else(|| {
                Error::Tool("Computer use is not configured on this execution host".into())
            })?;
        // Viewer observation has its own CU connection, so capture cannot replace
        // the agent's snapshot IDs or resume its paused input connection.
        let catalog = scope
            .tools(
                COMPUTER_USE_SERVER,
                None,
                ToolContext {
                    agent_id: format!("viewer:{chat}"),
                    call_id: new_id(),
                    cancel: CancellationToken::new(),
                    permission_mode: PermissionMode::Default,
                    read_only: false,
                },
            )
            .await?;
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
                serde_json::json!({"app":app,"windowId":window}),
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
        let current = self.desktops().current(chat).0;
        if current.app != state.app
            || current.window_id != Some(window)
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

    pub(crate) async fn desktop_tool(
        &self,
        chat: &str,
        name: &str,
        mut input: Value,
    ) -> Result<ToolOutput, Error> {
        validate_desktop_tool(name, &mut input)?;
        if !self.desktops().access(chat).active {
            return Err(Error::Tool("Computer access is off for this chat. Enable it in the composer before sending a new task.".into()));
        }
        if !self.turn_in_flight(chat) {
            return Err(Error::Tool(
                "Desktop tools require an active agent turn".into(),
            ));
        }
        let (pending, events, cancel, run, request, harness, consent) = {
            let runs = lock(&self.inner.runs);
            let handle = runs
                .get(chat)
                .filter(|h| !h.retiring.load(std::sync::atomic::Ordering::Acquire))
                .ok_or_else(|| Error::Tool("No active desktop agent run".into()))?;
            (
                handle.pending_inputs.clone(),
                handle.engine_tx.clone(),
                handle.interrupt_token.clone(),
                handle.run_id.clone(),
                handle.runtime_config.request.clone(),
                handle.runtime_config.harness_id,
                handle.desktop_consent.clone(),
            )
        };
        if request.plan || cancel.is_cancelled() {
            return Err(Error::Tool(
                "Desktop access is unavailable in plan mode or stopped turns".into(),
            ));
        }
        let extensions = self
            .inner
            .desktop_extensions
            .get()
            .ok_or_else(|| Error::Tool("Computer use is unavailable on this host".into()))?;
        // Provider MCP tools have already passed the originating harness's
        // reviewer. Asking here again would turn Auto into ask-on-every-input.
        // Unsupported harnesses must retain ask-first behavior.
        let reviewed_by_provider = request.sandbox.automatic_review()
            && SandboxLevel::automatic_review_support(&harness).is_ok();
        let policy = format!(
            "desktop:{chat}:{run}:{}:{reviewed_by_provider}",
            request.auto_approves_tools()
        );
        let scope = extensions.current().scope(request.cwd.clone().into(), Arc::new(move || policy.clone()))
            .filter(|s| s.computer_use())
            .ok_or_else(|| Error::Tool("Computer use is not configured on this execution host. Enable the trusted opcode-cu runtime in the host profile's harness/extensions.json; simulator tools do not control desktop apps.".into()))?;
        let scope = self.desktops().wrap(chat.into(), scope);
        if !request.auto_approves_tools() && !reviewed_by_provider {
            // Concurrent callers join this one task prompt. Cancelling the
            // owner drops the guard without manufacturing a user decision.
            let mut grant = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(Error::Interrupted),
                grant = consent.lock() => grant,
            };
            if *grant == Some(false) {
                return Err(Error::Tool(
                    "Computer use was declined for this turn".into(),
                ));
            }
            if grant.is_none() {
                let question_id = new_id();
                let mut questions = vec![UserInputQuestion {
                    id: question_id.clone(),
                    header: "Computer use".into(),
                    question: format!(
                        "Allow computer use for this task? Routine observations, clicks and typing may continue until this turn ends.\nFirst action: {name}\n{input}"
                    ),
                    options: vec!["Allow this task".into(), "Deny".into()],
                    multi_select: false,
                    prefill: None,
                    multiline: false,
                    approval_prompt: None,
                    approval: Some({
                        let mut approval = zuse_protocol::permission::ToolApproval::new(
                            "zuse:desktop_task",
                            serde_json::json!({"runId":run}),
                            "Allow this task",
                            "Deny",
                        );
                        approval.force_prompt = true;
                        approval
                    }),
                }];
                let automatic = self.prepare_permission_input(chat, &run, &mut questions);
                let answers = if questions.is_empty() {
                    automatic
                } else {
                    let permission_questions = questions.clone();
                    if let Some(filter) = self.inner.secret_filter.get() {
                        if !filter.questions(&mut questions) {
                            return Err(Error::Tool(
                                "Secret values cannot be exposed in desktop approvals".into(),
                            ));
                        }
                        redact_permission_display(&mut questions, filter);
                    }
                    for question in &mut questions {
                        question.approval = None;
                    }
                    let id = new_id();
                    struct Pending {
                        pending: PendingInputs,
                        events: mpsc::UnboundedSender<AgentEvent>,
                        id: String,
                    }
                    impl Drop for Pending {
                        fn drop(&mut self) {
                            if lock(&self.pending).remove(&self.id).is_some() {
                                let _ = self.events.send(AgentEvent::InputResolved {
                                    request_id: self.id.clone(),
                                });
                            }
                        }
                    }
                    let _pending = Pending {
                        pending: pending.clone(),
                        events: events.clone(),
                        id: id.clone(),
                    };
                    let (tx, rx) = oneshot::channel();
                    lock(&pending).insert(id.clone(), tx);
                    events
                        .send(AgentEvent::InputRequested {
                            request_id: id,
                            questions,
                        })
                        .map_err(|_| Error::Interrupted)?;
                    let reply = tokio::select! {
                        biased;
                        _ = cancel.cancelled() => return Err(Error::Interrupted),
                        reply = rx => reply.map_err(|_| Error::Interrupted)?,
                    };
                    self.finish_permission_input(chat, &run, &permission_questions, reply)
                };
                let allowed = answers
                    .iter()
                    .any(|a| a.question_id == question_id && a.labels == ["Allow this task"]);
                *grant = Some(allowed);
                if !allowed {
                    return Err(Error::Tool("Desktop tool permission denied".into()));
                }
            }
        }
        // Recheck the active turn and its posture after a potentially long approval.
        let current = lock(&self.inner.runs).get(chat).is_some_and(|h| {
            h.run_id == run
                && h.runtime_config.harness_id == harness
                && !h.runtime_config.request.plan
                && h.runtime_config.request.sandbox == request.sandbox
                && h.runtime_config.request.auto_approve == request.auto_approve
                && h.runtime_config.request.cwd == request.cwd
                && !h.retiring.load(std::sync::atomic::Ordering::Acquire)
        });
        if !current || cancel.is_cancelled() || !self.turn_in_flight(chat) {
            return Err(Error::Interrupted);
        }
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
