//! A conversation's settings belong to the server; the chat row here is a
//! cache. The lease poll brings the row up to date ([`EngineExecutor`]'s
//! `apply_settings`), and a pick an app still makes on this computer is sent
//! on ([`SettingsRpc`]), or the next change from the server would undo it.
//!
//! No loop: what the server sends is written straight to the engine, below
//! the layer that sends picks on.
use super::*;
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Duration};
use tokio::sync::watch;
use zuse_protocol::{
    ChatConfig,
    cloud::CloudRuntimeBootstrap,
    messages::{ComputerPick, SettingsPick, SettingsView},
};
use zuse_rpc::{RpcError, RpcReply, RpcService, methods};

/// Attempts to hand one pick to the server, about a minute together. After
/// that the pick stays on this computer only; the next message carries it.
const ATTEMPTS: u32 = 6;

pub struct SettingsRpc {
    inner: Arc<dyn RpcService>,
    core: Arc<EngineCore>,
    authority: crate::Authority,
    updates: watch::Receiver<CloudRuntimeBootstrap>,
}
impl SettingsRpc {
    pub fn new(
        inner: Arc<dyn RpcService>,
        core: Arc<EngineCore>,
        authority: crate::Authority,
        updates: watch::Receiver<CloudRuntimeBootstrap>,
    ) -> Arc<dyn RpcService> {
        Arc::new(Self {
            inner,
            core,
            authority,
            updates,
        })
    }
    /// The chats `method` may change the settings of, as they are now.
    fn picked(&self, method: &str, params: &Value) -> BTreeMap<String, ChatConfig> {
        let chats = match method {
            methods::MUTATE if params["op"] == "setChatConfig" => params["chatId"]
                .as_str()
                .map(str::to_owned)
                .into_iter()
                .collect(),
            _ if methods::current_name(method).unwrap_or(method)
                == zuse_protocol::control::INTERN_COMMAND =>
            {
                self.core
                    .interns
                    .list()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|intern| intern.coordinator_chat_id)
                    .collect()
            }
            _ => Vec::new(),
        };
        chats
            .into_iter()
            .filter_map(|chat| Some((chat.clone(), self.core.workspace.chat_config(&chat)?)))
            .collect()
    }
    fn send_on(&self, report: ComputerPick) {
        // One at a time, in the order they were made.
        static ORDER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let (authority, updates) = (self.authority.clone(), self.updates.clone());
        tokio::spawn(async move {
            let _turn = ORDER.lock().await;
            for attempt in 0..ATTEMPTS {
                let boot = updates.borrow().clone();
                match authority
                    .post(
                        &boot.workspace_id,
                        &["runtime", "conversation-settings"],
                        &boot.runtime_credential,
                        &serde_json::to_value(&report).unwrap_or_default(),
                    )
                    .await
                {
                    Ok(_) => return,
                    // A server from before conversation settings has no such
                    // address, and reads them from the next message.
                    Err(error) => {
                        tracing::debug!(%error, attempt, "a pick made here was not taken yet");
                        tokio::time::sleep(Duration::from_secs(1 << attempt)).await;
                    }
                }
            }
            tracing::warn!(session = %report.session_id, "a pick made here never reached the server");
        });
    }
}
#[async_trait::async_trait]
impl RpcService for SettingsRpc {
    async fn handle(&self, method: &str, params: Value) -> std::result::Result<RpcReply, RpcError> {
        let before = self.picked(method, &params);
        let reply = self.inner.handle(method, params).await?;
        for (session_id, before) in before {
            let Some(after) = self.core.workspace.chat_config(&session_id) else {
                continue;
            };
            let mut pick = SettingsPick::between(&before, &after);
            if self
                .core
                .interns
                .coordinator(&session_id)
                .is_ok_and(|intern| intern.is_some())
            {
                // Its access policy decides these, not a person.
                (pick.access, pick.plan) = (None, None);
            }
            if !pick.is_empty() {
                self.send_on(ComputerPick { session_id, pick });
            }
        }
        Ok(reply)
    }
}

impl EngineExecutor {
    /// Writes the server's settings of one conversation to its chat row and,
    /// for an Intern's, to the Intern, so the turns it starts itself use them.
    /// `false`: this computer has no such chat yet.
    pub(super) async fn write_settings(&self, view: &SettingsView) -> Result<bool> {
        let Some(settings) = &view.settings else {
            return Ok(true);
        };
        let Some(chat) = self.core.workspace.chat(&view.session_id)? else {
            return Ok(false);
        };
        ensure!(
            chat.id == self.thread || chat.thread_id.as_deref() == Some(&self.thread),
            "mailbox_conversation_scope_rejected"
        );
        let mut config = ChatConfig {
            harness: settings.harness,
            model: Some(settings.model.clone()),
            reasoning: settings.reasoning,
            model_options: settings.model_options.clone(),
            sandbox: settings.sandbox,
            plan: settings.plan.unwrap_or(false),
        };
        if let Some(intern) = self.core.interns.coordinator(&chat.id)? {
            zuse_engine::interns::Interns::set_access(&mut config);
            tracing::debug!(intern = %intern.id, "settings changed");
        } else if chat.config.as_ref() == Some(&config) {
            return Ok(true);
        }
        self.core
            .rpc_service()
            .handle(
                methods::MUTATE,
                json!({"op":"setChatConfig","chatId":chat.id,"config":config}),
            )
            .await
            .map_err(|error| anyhow::anyhow!("{error}"))?;
        Ok(true)
    }
}
