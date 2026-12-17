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
    core.set_hosted_thread(&bootstrap.chat_id);
    let id = crate::zappers::register_checkout(core, bootstrap, checkout)?;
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
/// The server refused registration because automations are off there.
fn server_disabled(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<crate::authority::Failure>()
        .is_some_and(|e| e.code == "automations_disabled")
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
                let response = match authority
                    .post(
                        &bootstrap.workspace_id,
                        &["runtime", "automations"],
                        &bootstrap.runtime_credential,
                        &serde_json::to_value(snapshot)?,
                    )
                    .await
                {
                    Ok(response) => response,
                    Err(error) => {
                        // The server has automations turned off: nothing here
                        // can run, so say it where automations are saved and
                        // switched on instead of retrying silently.
                        if server_disabled(&error) {
                            core.automations.set_server_disabled();
                        }
                        return Err(error);
                    }
                };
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
            Err(error) => {
                tracing::warn!(
                    error = %error,
                    "Automation synchronization deferred; durable work is retained"
                );
                tokio::select! {_=cancel.cancelled()=>return Ok(()),changed=credentials.changed()=>{if changed.is_err(){return Ok(())}synced=None},_=tokio::time::sleep(Duration::from_millis(retry))=>{}}
                retry = (retry * 2).min(60_000);
            }
        }
    }
}
