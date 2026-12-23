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

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, extract::State, routing::post};
    use zuse_engine::{EngineProfile, HarnessRegistry};
    use zuse_protocol::HarnessId;

    type Taken = Arc<std::sync::Mutex<Vec<Value>>>;

    /// INVARIANT MSG-14: a released app picks on the computer. The server learns it once,
    /// and what the server sends back is written without being sent again.
    #[tokio::test]
    async fn a_pick_made_here_goes_to_the_server_and_a_change_from_there_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let core = Arc::new(
            EngineCore::assemble_with_profile(
                EngineProfile::legacy_personal(dir.path(), "owner"),
                Arc::new(HarnessRegistry::new()),
                HarnessId::Codex,
                None,
            )
            .unwrap(),
        );
        let config = |sandbox: &str| json!({"harness":"codex","model":"fixture","reasoning":null,"sandbox":sandbox});
        core.rpc_service()
            .handle(methods::MUTATE, json!({"op":"createChat","chatId":"thread","deviceId":core.device_id,"cwd":dir.path(),"config":config("workspace-write")}))
            .await
            .unwrap();
        let taken = Taken::default();
        let app = Router::new()
            .route(
                "/v1/cloud/workspaces/task/runtime/conversation-settings",
                post(
                    |State(taken): State<Taken>, Json(body): Json<Value>| async move {
                        taken.lock().unwrap().push(body);
                        Json(json!({}))
                    },
                ),
            )
            .with_state(taken.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let authority =
            crate::Authority::new(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let boot: CloudRuntimeBootstrap = serde_json::from_value(json!({"workspaceId":"task","zuseAccountId":"owner","chatId":"thread","initialSessionId":"thread","runtimeCredential":"synthetic","runtimeGeneration":1,"gatewayEpoch":1,"runtimeCredentialExpiresAt":9007199254740000i64,"gatewayUrl":"wss://fixture.invalid","gatewayProtocol":"fixture","sealedTranscriptKey":"synthetic"})).unwrap();
        let (_credentials, updates) = watch::channel(boot);
        let rpc = SettingsRpc::new(core.rpc_service(), core.clone(), authority, updates);

        let expected = core.workspace.chat_config("thread");
        rpc.handle(methods::MUTATE, json!({"op":"setChatConfig","chatId":"thread","config":config("auto"),"expectedConfig":{"deviceId":core.device_id,"config":expected}}))
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while taken.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        let sent = json!({"sessionId":"thread","pick":{"access":"auto"}});
        assert_eq!(*taken.lock().unwrap(), [sent.clone()]);

        let executor = EngineExecutor {
            core: core.clone(),
            thread: "thread".into(),
            checkout: dir.path().into(),
            allow_test: false,
            task_context: None,
            progress: None,
        };
        let mut view: SettingsView = serde_json::from_value(
            json!({"sessionId":"thread","revision":7,"settings":config("danger-full-access")}),
        )
        .unwrap();
        assert!(executor.write_settings(&view).await.unwrap());
        assert_eq!(
            core.workspace.chat_config("thread").unwrap().sandbox,
            SandboxLevel::DangerFullAccess
        );
        view.session_id = "not-here-yet".into();
        assert!(!executor.write_settings(&view).await.unwrap());
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(*taken.lock().unwrap(), [sent], "no loop");
    }
}
