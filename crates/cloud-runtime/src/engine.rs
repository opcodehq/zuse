//! Native engine admission shared by the executable and cloud acceptance.
use anyhow::{Result, ensure};
use std::{path::PathBuf, sync::Arc};
use zuse_engine::EngineCore;
use zuse_protocol::SandboxLevel;
mod adoption;
pub use adoption::seed_adoption_titles;
mod binding;
pub use binding::TaskContext;
mod handoff_rpc;
mod preparation_rpc;
pub use crate::rpc_guard::CanonicalTaskRpc;
pub use handoff_rpc::{Checkout, HandoffRpc};
pub use preparation_rpc::PreparationRpc;

pub struct EngineExecutor {
    pub core: Arc<EngineCore>,
    pub thread: String,
    pub checkout: PathBuf,
    pub allow_test: bool,
    pub task_context: Option<TaskContext>,
    pub progress: Option<Arc<crate::task_progress::Publisher>>,
    /// The logins this computer's agents start on.
    pub accounts: Option<crate::grants::ProviderBrokers>,
}
impl EngineExecutor {
    fn conversation(&self, session: &str) -> Result<zuse_protocol::Chat> {
        let chat = self
            .core
            .workspace
            .chat(session)?
            .ok_or_else(|| anyhow::anyhow!("mailbox_conversation_missing"))?;
        ensure!(
            chat.id == self.thread || chat.thread_id.as_deref() == Some(&self.thread),
            "mailbox_conversation_scope_rejected"
        );
        ensure!(
            !chat.archived && chat.device_id == self.core.device_id,
            "mailbox_conversation_unavailable"
        );
        Ok(chat)
    }
}
#[async_trait::async_trait]
impl crate::mailbox::Executor for EngineExecutor {
    async fn never_launched(&self, command: &str) -> Result<bool> {
        match &self.progress {
            Some(progress) => progress.never_launched(command),
            None => Ok(false),
        }
    }
    async fn quarantine(&self, session: &str, command: &str, fingerprint: &str) -> Result<()> {
        let Some(chat) = self.core.workspace.chat(session)? else {
            return Ok(());
        };
        ensure!(
            chat.id == self.thread || chat.thread_id.as_deref() == Some(&self.thread),
            "mailbox_conversation_scope_rejected"
        );
        self.core
            .chat_runtime
            .quarantine(session, command, fingerprint)?;
        Ok(())
    }

    async fn stopped_unsent(
        &self,
        payload: &zuse_protocol::cloud_commands::CloudSessionCommand,
        fingerprint: &str,
        created_at: i64,
    ) -> Result<bool> {
        let zuse_protocol::session_commands::SessionCommandPayload::Run {
            request,
            message_id,
        } = &payload.payload
        else {
            return Ok(false);
        };
        // Without the turn's own report nothing would say how it ended.
        let Some(progress) = &self.progress else {
            return Ok(false);
        };
        // A conversation this computer has no row of has no queue either.
        let unsent = self.core.workspace.chat(&payload.session_id)?.is_none()
            || self.core.chat_runtime.stop_unsent(
                &payload.session_id,
                &payload.command_id,
                message_id,
                &request.prompt,
                created_at,
            )?;
        if unsent {
            progress.stopped_unsent(payload, fingerprint)?;
        }
        Ok(unsent)
    }

    async fn native_admitted(
        &self,
        payload: &zuse_protocol::cloud_commands::CloudSessionCommand,
        fingerprint: &str,
    ) -> Result<bool> {
        let Some(chat) = self.core.workspace.chat(&payload.session_id)? else {
            return Ok(false);
        };
        ensure!(
            chat.id == self.thread || chat.thread_id.as_deref() == Some(&self.thread),
            "mailbox_conversation_scope_rejected"
        );
        Ok(self.core.chat_runtime.admitted(
            &payload.session_id,
            &payload.command_id,
            fingerprint,
        )?)
    }
    async fn place(&self, session: &str, command: &str, place: i64) -> Result<()> {
        Ok(self.core.chat_runtime.place(session, command, place)?)
    }
    async fn admit_native(
        &self,
        payload: &zuse_protocol::cloud_commands::CloudSessionCommand,
        fingerprint: &str,
        created_at: i64,
    ) -> Result<()> {
        // Check before the first write (the progress row), so a refusal is
        // definitive and never leaves the conversation awaiting review.
        let checked = self.check_task_binding(payload)?;
        if let Some(progress) = &self.progress {
            progress.register(payload, fingerprint)?;
        }
        let payload = self.bind_task(payload, checked).await?;
        self.conversation(&payload.session_id)?;
        if matches!(
            payload.payload,
            zuse_protocol::session_commands::SessionCommandPayload::Interrupt {}
        ) && let Some(binding) = &payload.runtime_binding
        {
            let target = match (&binding.interrupt_command_id, &binding.interrupt_message_id) {
                (Some(command), Some(message)) => Some((command.as_str(), message.as_str())),
                (None, None) => None,
                _ => anyhow::bail!("cloud_interrupt_target_invalid"),
            };
            self.core.chat_runtime.bind_interrupt(
                &payload.session_id,
                &payload.command_id,
                target,
            )?;
        }

        if let zuse_protocol::session_commands::SessionCommandPayload::Run {
            request,
            message_id,
        } = &payload.payload
        {
            ensure!(
                !message_id.is_empty() && message_id.len() <= 512,
                "mailbox_message_identity_invalid"
            );
            ensure!(!request.cwd.is_empty(), "mailbox_checkout_missing");
            let harness = request.harness.or_else(|| {
                self.core
                    .workspace
                    .chat_config(&payload.session_id)
                    .map(|config| config.harness)
            });
            ensure!(
                harness != Some(zuse_protocol::HarnessId::Mock) || self.allow_test,
                "runtime_test_harness_disabled"
            );
        }
        let mut run = payload.payload.clone();
        if payload
            .runtime_binding
            .as_ref()
            .is_some_and(|binding| binding.cut_off)
            && let zuse_protocol::session_commands::SessionCommandPayload::Run { request, .. } =
                &mut run
        {
            request.prompt = zuse_protocol::cloud_task_commands::mark_cut_off(&request.prompt);
        }
        // The agent launches only for a start the server has taken
        // ([`crate::task_progress::Publisher::started`]).
        if matches!(
            payload.payload,
            zuse_protocol::session_commands::SessionCommandPayload::Run { .. }
        ) && let (Some(progress), Some(context)) = (&self.progress, &self.task_context)
        {
            let (authority, updates) = context.server();
            if !progress
                .started(&payload.command_id, authority, updates)
                .await?
            {
                tracing::info!(command = %payload.command_id, "Not launched: the server says this attempt is over");
                return Ok(());
            }
        }
        if let (
            Some(accounts),
            zuse_protocol::session_commands::SessionCommandPayload::Run { request, .. },
        ) = (&self.accounts, &run)
        {
            accounts.use_account(request).await;
        }
        let entry = zuse_doc::SessionCommandEntry {
            id: payload.command_id.clone(),
            payload: run,
            issued_by: format!("cloud-mailbox:{fingerprint}"),
            issued_at: created_at,
            based_on: payload.based_on.clone(),
            expires_at: Some(payload.expires_at.unwrap_or(9_007_199_254_740_991)),
            status: zuse_doc::SessionCommandStatus::Pending,
            resolution: None,
        };
        self.core
            .chat_runtime
            .admit(&payload.session_id, entry, payload.author.as_ref())
            .await?;
        Ok(())
    }
    async fn admit_intern_call(
        &self,
        call: &zuse_protocol::intern_relay::Call,
        _fingerprint: &str,
    ) -> Result<zuse_protocol::intern_relay::Reply> {
        crate::mailbox::run_intern_call(&*self.core.rpc_service(), call).await
    }
    async fn admitted(
        &self,
        payload: &crate::mailbox::MessageSend,
        fingerprint: &str,
    ) -> Result<bool> {
        let Some(chat) = self.core.workspace.chat(&payload.session_id)? else {
            return Ok(false);
        };
        ensure!(
            chat.id == self.thread || chat.thread_id.as_deref() == Some(&self.thread),
            "mailbox_conversation_scope_rejected"
        );
        Ok(self.core.chat_runtime.admitted(
            &payload.session_id,
            &payload.command_id,
            fingerprint,
        )?)
    }
    async fn admit(
        &self,
        payload: &crate::mailbox::MessageSend,
        fingerprint: &str,
        created_at: i64,
    ) -> Result<()> {
        let chat = self
            .core
            .workspace
            .chat(&payload.session_id)?
            .ok_or_else(|| crate::mailbox::reject("mailbox_conversation_missing"))?;
        crate::mailbox::require(
            chat.id == self.thread || chat.thread_id.as_deref() == Some(&self.thread),
            "mailbox_conversation_scope_rejected",
        )?;
        crate::mailbox::require(
            !chat.archived && chat.device_id == self.core.device_id,
            "mailbox_conversation_unavailable",
        )?;
        let config = self
            .core
            .workspace
            .chat_config(&chat.id)
            .or_else(|| self.core.workspace.chat_config(&self.thread))
            .ok_or_else(|| crate::mailbox::reject("mailbox_conversation_settings_missing"))?;
        crate::mailbox::require(
            config.harness != zuse_protocol::HarnessId::Mock || self.allow_test,
            "runtime_test_harness_disabled",
        )?;
        let cwd = chat
            .cwd
            .as_deref()
            .unwrap_or_else(|| self.checkout.to_str().unwrap_or(""));
        crate::mailbox::require(!cwd.is_empty(), "mailbox_checkout_missing")?;
        let model_options = match &payload.model_options {
            Some(options) => serde_json::to_value(options)?,
            None => serde_json::to_value(&config.model_options)?,
        };
        let entry: zuse_doc::SessionCommandEntry = serde_json::from_value(
            serde_json::json!({"id":payload.command_id,"payload":{"kind":"run","messageId":payload.client_message_id,"request":{"prompt":payload.prompt(),"harness":config.harness,"model":config.model,"reasoning":config.reasoning,"modelOptions":model_options,"cwd":cwd,"sandbox":config.sandbox,"plan":config.plan,"autoApprove":config.sandbox==SandboxLevel::DangerFullAccess}},"issuedBy":format!("cloud-mailbox:{fingerprint}"),"issuedAt":created_at,"expiresAt":9_007_199_254_740_991i64,"status":"pending"}),
        )?;
        self.core
            .chat_runtime
            .admit(&payload.session_id, entry, payload.source.as_ref())
            .await?;
        Ok(())
    }
}
