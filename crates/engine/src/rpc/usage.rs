use super::*;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use zuse_protocol::usage::{InternSummaryRequest, ScopedSummary, SummaryRequest};

#[derive(Clone, Default)]
pub(super) struct PairedUsageCache(Arc<Mutex<BTreeMap<String, ScopedSummary>>>);

impl PairedUsageCache {
    pub(super) fn clear(&self) {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clear();
    }

    fn save(&self, key: String, report: Option<ScopedSummary>) {
        let mut records = self.0.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(report) = report {
            if records.len() >= 128 {
                records.retain(|_, saved| {
                    saved.generated_at > chrono::Utc::now() - chrono::Duration::hours(12)
                });
                if records.len() >= 128 {
                    records.clear();
                }
            }
            records.insert(key, report);
        } else {
            records.remove(&key);
        }
    }

    fn stale(&self, key: &str) -> Option<ScopedSummary> {
        let mut report = self
            .0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(key)?
            .clone();
        if report.generated_at < chrono::Utc::now() - chrono::Duration::hours(12) {
            return None;
        }
        report.partial = true;
        Some(report)
    }
}

impl EngineRpc {
    pub(super) async fn intern_usage(
        &self,
        request: InternSummaryRequest,
    ) -> Result<ScopedSummary, RpcError> {
        if request
            .since
            .zip(request.until)
            .is_some_and(|(since, until)| since > until)
        {
            return Err(RpcError::BadParams(
                "Usage start must precede its end.".into(),
            ));
        }
        let intern = self
            .interns
            .as_ref()
            .ok_or_else(|| RpcError::Failed("Intern usage is unavailable on this host.".into()))?
            .get(&request.intern_id)
            .map_err(usage_error)?;
        let owner = self.auth.as_ref().map(Auth::state);
        let home = self.doc_host.device_id();
        let mut members = std::collections::BTreeSet::new();
        for id in
            std::iter::once(&intern.coordinator_chat_id).chain(&intern.previous_coordinator_chats)
        {
            members.insert((home.to_owned(), id.clone()));
        }
        for worker in intern.workers {
            members.insert((worker.device_id, worker.chat_id));
        }
        let local = if request.cloud_only {
            None
        } else if let Some(usage) = self.usage.as_ref() {
            usage.attributed(&self.workspace, home, false).await.ok()
        } else {
            None
        };
        use futures::StreamExt;
        let mut reports = futures::stream::iter(members)
            .map(|(device, chat)| {
                let local = local.as_deref();
                let owner = &owner;
                async move {
                    let mut scope = SummaryRequest {
                        machine_id: Some(device.clone()),
                        chat_id: Some(chat),
                        thread_id: None,
                        since: request.since,
                        until: request.until,
                    };
                    let value = if let Some(workspace) = device.strip_prefix("cloud:") {
                        scope.machine_id = Some(workspace.into());
                        let identity =
                            crate::cloud::identity::CloudIdentity::workspace(self.auth()?.clone())
                                .with_account(self.account.clone());
                        let reply = crate::cloud::handle(
                            &identity,
                            methods::CLOUD_AGENT_USAGE,
                            serde_json::to_value(scope).map_err(usage_error)?,
                        )
                        .await
                        .map_err(crate::cloud::rpc_error)?;
                        serde_json::from_value(reply["data"].clone()).map_err(usage_error)?
                    } else if request.cloud_only {
                        return Ok(None);
                    } else if device == home {
                        let records = local
                            .ok_or_else(|| RpcError::Failed("Local usage unavailable.".into()))?;
                        zuse_usage::aggregate::scoped_summary(
                            records,
                            &scope,
                            false,
                            chrono::Utc::now(),
                        )
                    } else {
                        let scope_key = serde_json::json!([owner, scope]).to_string();
                        let mut params = serde_json::to_value(scope).map_err(usage_error)?;
                        params["targetDeviceId"] = serde_json::json!(device);
                        match self
                            .forward(&device, zuse_protocol::usage::SUMMARY, params)
                            .await
                        {
                            Ok(RpcReply::Value(value)) => {
                                let report: ScopedSummary =
                                    serde_json::from_value(value).map_err(usage_error)?;
                                self.paired_usage.save(scope_key, Some(report.clone()));
                                report
                            }
                            Err(error)
                                if should_invalidate_link(&error)
                                    && self
                                        .workspace
                                        .read_devices()
                                        .map_err(usage_error)?
                                        .iter()
                                        .any(|row| row.id == device) =>
                            {
                                self.paired_usage.stale(&scope_key).ok_or(error)?
                            }
                            Err(error) => {
                                self.paired_usage.save(scope_key, None);
                                return Err(error);
                            }
                            _ => return Err(RpcError::Failed("Paired usage unavailable.".into())),
                        }
                    };
                    Ok::<_, RpcError>(Some(value))
                }
            })
            .buffer_unordered(8);
        let mut partial = false;
        let mut available = Vec::new();
        while let Some(report) = reports.next().await {
            match report {
                Ok(Some(report)) => available.push(report),
                Ok(None) => {}
                Err(_) => partial = true,
            }
        }
        if self.auth.as_ref().map(Auth::state) != owner {
            return Err(RpcError::Failed(
                "Usage account changed. Reopen usage to refresh.".into(),
            ));
        }
        Ok(zuse_usage::aggregate::merge_scoped(
            available,
            partial,
            chrono::Utc::now(),
        ))
    }
}

pub(super) fn usage_error(error: impl std::fmt::Display) -> RpcError {
    RpcError::Failed(error.to_string())
}
