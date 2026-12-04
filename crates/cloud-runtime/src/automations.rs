//! Cloud registration/event bridge. Every ACK follows canonical host persistence.
//! Definitions and run history stay in the engine; this task owns no execution path.
use crate::Authority;
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{path::Path, sync::Arc, time::Duration};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use zuse_engine::EngineCore;
use zuse_protocol::{automation::*, cloud::CloudRuntimeBootstrap};

impl Authority {
    async fn automation_events(
        &self,
        bootstrap: &CloudRuntimeBootstrap,
    ) -> Result<Vec<AutomationDelivery>> {
        let mut url = reqwest::Url::parse(&self.origin())?;
        url.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("automation_origin_invalid"))?
            .extend([
                "v1",
                "cloud",
                "workspaces",
                &bootstrap.workspace_id,
                "runtime",
                "automation-events",
            ]);
        url.query_pairs_mut().append_pair("wait_ms", "25000");
        let mut response = self
            .http()
            .get(url)
            .timeout(Duration::from_secs(30))
            .bearer_auth(&bootstrap.runtime_credential)
            .send()
            .await?;
        ensure!(
            response.status().is_success(),
            "automation_events_unavailable"
        );
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(
                bytes.len() + chunk.len() <= 8 * 1024 * 1024,
                "automation_response_too_large"
            );
            bytes.extend_from_slice(&chunk)
        }
        let result: Value = serde_json::from_slice(&bytes)?;
        Ok(serde_json::from_value(result["events"].clone())?)
    }
}
/// Assign the cloud checkout as a real project, so the native editor and agent
/// tools use exactly the same project-scoped automation surface as desktop.
pub fn attach_project(
    core: &EngineCore,
    bootstrap: &CloudRuntimeBootstrap,
    checkout: &Path,
) -> Result<()> {
    core.automations.set_hosted(&bootstrap.chat_id);
    let id = format!("cloud-project:{}", bootstrap.workspace_id);
    core.workspace.create_space(
        &id,
        &core.device_id,
        checkout
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("Invalid checkout path"))?,
        Some("Cloud project".into()),
        true,
    )?;
    for mut chat in core.workspace.read_chats()? {
        if chat.device_id == core.device_id
            && (chat.id == bootstrap.chat_id
                || chat.thread_id.as_deref() == Some(&bootstrap.chat_id))
            && chat.space_id.is_none()
        {
            chat.space_id = Some(id.clone());
            core.workspace.import_chat_row(&chat)?;
        }
    }
    Ok(())
}
async fn flush_results(
    core: &EngineCore,
    authority: &Authority,
    bootstrap: &CloudRuntimeBootstrap,
) -> Result<()> {
    let mut failure = None;
    for (id, run_id) in core.automations.pending_cloud_acks() {
        match authority
            .post(
                &bootstrap.workspace_id,
                &["runtime", "automation-events", "ack"],
                &bootstrap.runtime_credential,
                &json!({"id":id,"runId":run_id}),
            )
            .await
        {
            Ok(_) => core
                .automations
                .cloud_acknowledged(&id)
                .map_err(anyhow::Error::msg)?,
            Err(error)
                if error
                    .downcast_ref::<crate::authority::Failure>()
                    .is_some_and(|e| e.code == "automation_event_missing") =>
            {
                core.automations
                    .cloud_result_sent(&id)
                    .map_err(anyhow::Error::msg)?
            }
            Err(error) => failure = Some(error),
        }
    }
    for result in core.automations.pending_cloud_results() {
        let id = result.id.clone();
        match authority
            .post(
                &bootstrap.workspace_id,
                &["runtime", "automation-events", "result"],
                &bootstrap.runtime_credential,
                &serde_json::to_value(result)?,
            )
            .await
        {
            Ok(_) => core
                .automations
                .cloud_result_sent(&id)
                .map_err(anyhow::Error::msg)?,
            Err(error)
                if error
                    .downcast_ref::<crate::authority::Failure>()
                    .is_some_and(|e| e.code == "automation_event_missing") =>
            {
                core.automations
                    .cloud_result_sent(&id)
                    .map_err(anyhow::Error::msg)?
            }
            Err(error) => failure = Some(error),
        }
    }
    for (_, run) in core.automations.pending_notifications() {
        let text = run
            .output
            .as_deref()
            .or(run.error.as_deref())
            .unwrap_or("Automation finished");
        match authority.post(&bootstrap.workspace_id,&["runtime","automation-notifications"],&bootstrap.runtime_credential,&json!({"automationId":run.automation_id,"runId":run.id,"status":run.status,"text":text})).await { Ok(_)=>core.automations.notification_sent(&run.id).map_err(anyhow::Error::msg)?,Err(error)=>failure=Some(error) }
    }
    if let Some(error) = failure {
        Err(error)
    } else {
        Ok(())
    }
}
pub async fn run(
    core: Arc<EngineCore>,
    authority: Authority,
    mut credentials: watch::Receiver<CloudRuntimeBootstrap>,
    cancel: CancellationToken,
) -> Result<()> {
    let mut changes = core.automations.watch();
    let mut synced = None;
    let mut retry = 1000;
    let mut flush_retry = 1000;
    let mut flush_after = tokio::time::Instant::now();
    let mut registered_at = tokio::time::Instant::now();
    loop {
        if cancel.is_cancelled() {
            return Ok(());
        }
        let bootstrap = credentials.borrow().clone();
        let result = async {
            let snapshot = core.automations.snapshot();
            let encoded = serde_json::to_vec(&snapshot)?;
            if synced.as_ref() != Some(&encoded)
                || registered_at.elapsed() >= Duration::from_secs(60)
            {
                let response = authority
                    .post(
                        &bootstrap.workspace_id,
                        &["runtime", "automations"],
                        &bootstrap.runtime_credential,
                        &serde_json::to_value(snapshot)?,
                    )
                    .await?;
                core.automations.set_hooks(
                    serde_json::from_value(response["hooks"].clone())?,
                    response["emailNotifications"] == true,
                    response["slackNotifications"] == true,
                );
                let mut info = response
                    .get("integrations")
                    .filter(|value| value.is_object())
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                info["slackIngressConfigured"] =
                    json!(info["slackConfigured"].as_bool().unwrap_or(false));
                info["githubIngressConfigured"] =
                    json!(info["githubConfigured"].as_bool().unwrap_or(false));
                core.automations.set_integration_info(info);
                synced = Some(encoded);
                registered_at = tokio::time::Instant::now();
            }
            if tokio::time::Instant::now() >= flush_after {
                match tokio::time::timeout(
                    Duration::from_secs(5),
                    flush_results(&core, &authority, &bootstrap),
                )
                .await
                {
                    Ok(Ok(())) => {
                        flush_retry = 1000;
                        flush_after = tokio::time::Instant::now();
                    }
                    _ => {
                        tracing::warn!(
                            "Automation result delivery deferred; incoming events remain available"
                        );
                        flush_after =
                            tokio::time::Instant::now() + Duration::from_millis(flush_retry);
                        flush_retry = (flush_retry * 2).min(60_000);
                    }
                }
            }
            let events = tokio::select! {
                _ = cancel.cancelled() => return Ok::<_, anyhow::Error>(()),
                changed = credentials.changed() => {
                    if changed.is_err() { cancel.cancel(); }
                    synced = None;
                    return Ok(());
                },
                changed = changes.changed() => {
                    if changed.is_err() { cancel.cancel(); }
                    return Ok(());
                },
                result = authority.automation_events(&bootstrap) => result?,
            };
            for delivery in events {
                let id = delivery.id.clone();
                let response = match core.automations.accept_delivery(delivery).await {
                    Ok(run) => json!({"id":id,"runId":run.id}),
                    Err(error) if error == "automation_definition_missing" => {
                        json!({"id":id,"rejection":"definition_missing"})
                    }
                    Err(error) if error == "automation_definition_changed" => {
                        json!({"id":id,"rejection":"definition_changed"})
                    }
                    Err(error) if error == "automation_event_rejected" => {
                        json!({"id":id,"rejection":"event_rejected"})
                    }
                    Err(error) => return Err(anyhow::Error::msg(error)),
                };
                authority
                    .post(
                        &bootstrap.workspace_id,
                        &["runtime", "automation-events", "ack"],
                        &bootstrap.runtime_credential,
                        &response,
                    )
                    .await?;
                if response.get("runId").is_some() {
                    core.automations
                        .cloud_acknowledged(&id)
                        .map_err(anyhow::Error::msg)?;
                }
            }
            Ok(())
        }
        .await;
        match result {
            Ok(()) => retry = 1000,
            Err(_) => {
                tracing::warn!("Automation synchronization deferred; durable work is retained");
                tokio::select! {_=cancel.cancelled()=>return Ok(()),changed=credentials.changed()=>{if changed.is_err(){return Ok(())}synced=None},_=tokio::time::sleep(Duration::from_millis(retry))=>{}}
                retry = (retry * 2).min(60_000);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, extract::State, routing::post};
    use std::sync::Mutex;
    use zuse_engine::{EngineProfile, HarnessRegistry};
    use zuse_protocol::{ChatConfig, HarnessId, SandboxLevel};

    #[derive(Default)]
    struct Calls {
        ack_attempts: usize,
        result_attempts: usize,
        admitted: bool,
    }
    async fn ack(
        State(state): State<Arc<Mutex<Calls>>>,
        Json(body): Json<Value>,
    ) -> (axum::http::StatusCode, Json<Value>) {
        let mut state = state.lock().unwrap();
        state.ack_attempts += 1;
        if body["id"] == "expired" {
            return (
                axum::http::StatusCode::NOT_FOUND,
                Json(json!({"error":"automation_event_missing"})),
            );
        }
        // Simulate an ACK whose response was lost. The remote commit succeeded.
        state.admitted = true;
        if state.ack_attempts == 1 {
            (
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error":"unavailable"})),
            )
        } else {
            (axum::http::StatusCode::OK, Json(json!({"ok":true})))
        }
    }
    async fn result(State(state): State<Arc<Mutex<Calls>>>, Json(_): Json<Value>) -> Json<Value> {
        let mut state = state.lock().unwrap();
        assert!(state.admitted);
        assert!(state.ack_attempts >= 2);
        state.result_attempts += 1;
        Json(json!({"ok":true}))
    }
    async fn fixture() -> (tempfile::TempDir, Arc<EngineCore>, Automation) {
        let dir = tempfile::tempdir().unwrap();
        let core = Arc::new(
            EngineCore::assemble_with_profile(
                EngineProfile::local(dir.path()).unwrap(),
                Arc::new(HarnessRegistry::new()),
                HarnessId::Mock,
                None,
            )
            .unwrap(),
        );
        core.automations.shutdown().await;
        core.automations.set_hosted("root");
        core.automations.set_hooks(vec![], false, false);
        core.workspace
            .create_space(
                "project",
                &core.device_id,
                dir.path().to_str().unwrap(),
                None,
                false,
            )
            .unwrap();
        let automation = core
            .automations
            .save(AutomationSave {
                id: None,
                expected_revision: None,
                config: AutomationConfig {
                    project_id: "project".into(),
                    name: "Test".into(),
                    description: String::new(),
                    enabled: true,
                    triggers: vec![AutomationTrigger::Webhook {}],
                    action: AutomationAction::NewSession,
                    session_id: None,
                    prompt: "Review".into(),
                    agent: ChatConfig {
                        plan: false,
                        harness: HarnessId::Mock,
                        model: None,
                        reasoning: None,
                        model_options: Default::default(),
                        sandbox: SandboxLevel::WorkspaceWrite,
                    },
                    queue: Default::default(),
                    rate_limit: Default::default(),
                    notifications: vec![],
                    cloud_machine: None,
                },
            })
            .await
            .unwrap();
        (dir, core, automation)
    }
    fn bootstrap() -> CloudRuntimeBootstrap {
        serde_json::from_value(json!({"workspaceId":"workspace","zuseAccountId":"account","chatId":"root","initialSessionId":"session","runtimeCredential":"fixture-only","runtimeGeneration":1,"gatewayEpoch":1,"runtimeCredentialExpiresAt":i64::MAX,"gatewayUrl":"http://127.0.0.1/","gatewayProtocol":"test","sealedTranscriptKey":"fixture"})).unwrap()
    }
    #[tokio::test]
    async fn lost_ack_is_recovered_before_a_terminal_result_is_delivered() {
        let calls = Arc::new(Mutex::new(Calls::default()));
        let router = Router::new()
            .route(
                "/v1/cloud/workspaces/workspace/runtime/automation-events/ack",
                post(ack),
            )
            .route(
                "/v1/cloud/workspaces/workspace/runtime/automation-events/result",
                post(result),
            )
            .with_state(calls.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let authority =
            Authority::new(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let (_dir, core, automation) = fixture().await;
        let run = core
            .automations
            .accept_delivery(AutomationDelivery {
                id: "receipt".into(),
                revision: automation.revision,
                event: AutomationDispatch {
                    automation_id: automation.id.clone(),
                    event_id: "event".into(),
                    source: "webhook".into(),
                    prompt: String::new(),
                    context: Default::default(),
                },
            })
            .await
            .unwrap();
        core.automations.cancel(&run.id).await.unwrap();
        let bootstrap = bootstrap();
        assert!(flush_results(&core, &authority, &bootstrap).await.is_err());
        assert_eq!(calls.lock().unwrap().result_attempts, 0);
        assert!(core.automations.pending_cloud_results().is_empty());
        flush_results(&core, &authority, &bootstrap).await.unwrap();
        assert_eq!(calls.lock().unwrap().ack_attempts, 2);
        assert_eq!(calls.lock().unwrap().result_attempts, 1);
        assert!(core.automations.pending_cloud_acks().is_empty());
        assert!(core.automations.pending_cloud_results().is_empty());
        for id in ["expired", "healthy"] {
            let run = core
                .automations
                .accept_delivery(AutomationDelivery {
                    id: id.into(),
                    revision: automation.revision,
                    event: AutomationDispatch {
                        automation_id: automation.id.clone(),
                        event_id: id.into(),
                        source: "webhook".into(),
                        prompt: String::new(),
                        context: Default::default(),
                    },
                })
                .await
                .unwrap();
            core.automations.cancel(&run.id).await.unwrap();
        }
        flush_results(&core, &authority, &bootstrap).await.unwrap();
        assert_eq!(
            calls.lock().unwrap().result_attempts,
            2,
            "An expired receipt must retire without blocking another result"
        );
        assert!(core.automations.pending_cloud_acks().is_empty());
        assert!(core.automations.pending_cloud_results().is_empty());
        core.shutdown().await;
        server.abort();
    }
    #[tokio::test]
    async fn failing_results_do_not_block_new_events() {
        use axum::routing::get;
        let (_dir, core, automation) = fixture().await;
        let delivery = |id: &str| AutomationDelivery {
            id: id.into(),
            revision: automation.revision,
            event: AutomationDispatch {
                automation_id: automation.id.clone(),
                event_id: id.into(),
                source: "webhook".into(),
                prompt: String::new(),
                context: Default::default(),
            },
        };
        let old = core
            .automations
            .accept_delivery(delivery("old"))
            .await
            .unwrap();
        core.automations.cancel(&old.id).await.unwrap();
        core.automations.cloud_acknowledged("old").unwrap();
        let next = Arc::new(Mutex::new(Some(delivery("new"))));
        let delivered = Arc::new(tokio::sync::Notify::new());
        let acked = delivered.clone();
        let router=Router::new()
            .route("/v1/cloud/workspaces/workspace/runtime/automations",post(||async{Json(json!({"hooks":[],"integrations":{"slackConfigured":true,"githubConfigured":false},"emailNotifications":false,"slackNotifications":true}))}))
            .route("/v1/cloud/workspaces/workspace/runtime/automation-events/result",post(||async{(axum::http::StatusCode::SERVICE_UNAVAILABLE,Json(json!({"error":"unavailable"})))}))
            .route("/v1/cloud/workspaces/workspace/runtime/automation-events/ack",post(move ||{let acked=acked.clone();async move{acked.notify_one();Json(json!({"ok":true}))}}))
            .route("/v1/cloud/workspaces/workspace/runtime/automation-events",get(move ||{let next=next.clone();async move {
                let events=next.lock().unwrap().take().into_iter().collect::<Vec<_>>();
                if events.is_empty(){tokio::time::sleep(Duration::from_millis(100)).await;}
                Json(json!({"events":events}))
            }}));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let authority =
            Authority::new(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let (_sender, credentials) = watch::channel(bootstrap());
        let cancel = CancellationToken::new();
        let bridge = tokio::spawn(run(core.clone(), authority, credentials, cancel.clone()));
        tokio::time::timeout(Duration::from_secs(3), delivered.notified())
            .await
            .expect("failed result must not starve new event admission");
        assert_eq!(core.automations.runs(&automation.id, 100).len(), 2);
        assert_eq!(
            core.automations.capabilities()["slackIngressConfigured"],
            true
        );
        assert_eq!(core.automations.pending_cloud_results().len(), 1);
        cancel.cancel();
        bridge.await.unwrap().unwrap();
        core.shutdown().await;
        server.abort();
    }
}
