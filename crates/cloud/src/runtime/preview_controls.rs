//! Durable preview settings. Listing never changes computer activity or wakes it.
use super::*;
use crate::access::{Access, Permission};
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConfigureRequest {
    pub request_id: String,
    pub expected_revision: i64,
    pub start_command: String,
    #[serde(default)]
    pub relative_cwd: String,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccessRequest {
    pub request_id: String,
    pub expected_revision: i64,
    pub recipients: Vec<String>,
    #[serde(default)]
    pub revoked: Option<bool>,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StopRequest {
    pub request_id: String,
    pub expected_revision: i64,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuntimeConfigureRequest {
    pub service_id: String,
    pub request_id: String,
    pub expected_revision: i64,
    pub start_command: String,
    #[serde(default)]
    pub relative_cwd: String,
}
fn uuid(id: &str) -> Result<(), ApiError> {
    if uuid::Uuid::parse_str(id).is_ok_and(|v| v.to_string() == id) {
        Ok(())
    } else {
        Err(ApiError::bad_request("invalid_preview_request_id"))
    }
}
fn authorize(row: &Value, access: &Access, edit: bool) -> Result<(), ApiError> {
    let permission =
        access.workspace_permission(required(row, "account_id")?, &row["request_config"])?;
    if edit && permission != Permission::Edit {
        return Err(ApiError::forbidden("workspace_access_denied"));
    }
    Ok(())
}
pub(super) fn registry(row: &Value) -> Value {
    let existing = &row["request_config"]["cloudPreviews"];
    if existing.is_object() {
        existing.clone()
    } else {
        json!({"revision":1,"recipients":[],"revoked":false,"services":[],"receipts":[]})
    }
}
fn view(row: &Value, registry: &Value, startup: bool) -> Value {
    let current = chrono::Utc::now().timestamp_millis();
    let workspace_state = if row["desired_state"] != "ready" {
        row["desired_state"].as_str().unwrap_or("unavailable")
    } else {
        row["state"].as_str().unwrap_or("unavailable")
    };
    let services = registry["services"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| {
            !startup
                || (!s["disabled"].as_bool().unwrap_or(false)
                    && s["startCommand"].as_str().is_some())
        })
        .map(|s| {
            let mut s = s.clone();
            s["state"] = json!(if registry["revoked"] == true || s["disabled"] == true {
                "stopped"
            } else if workspace_state != "ready" || row["desired_state"] != "ready" {
                workspace_state
            } else if s["lastSeenAt"]
                .as_i64()
                .is_some_and(|v| v > current - 90000)
            {
                "ready"
            } else {
                "stopped"
            });
            if let Some(object) = s.as_object_mut() {
                object.remove("lastSeenAt");
            }
            s
        })
        .collect::<Vec<_>>();
    json!({"workspaceId":row["workspace_id"],"state":workspace_state,"revision":registry["revision"],"recipients":registry["recipients"],"revoked":registry["revoked"],"services":if startup&&registry["revoked"]==true{vec![]}else{services}})
}
fn fingerprint(
    action: &str,
    service: Option<&str>,
    request: &impl Serialize,
) -> Result<String, ApiError> {
    Ok(format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&(action, service, request))
                .map_err(|_| ApiError::bad_request("invalid_preview_configuration"))?
        )
    ))
}
fn replay(registry: &Value, id: &str, fp: &str) -> Result<Option<Value>, ApiError> {
    let receipt = registry["receipts"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|r| r["requestId"] == id);
    match receipt {
        Some(r) if r["fingerprint"] == fp => Ok(Some(r["result"].clone())),
        Some(_) => Err(ApiError::conflict("preview_idempotency_conflict")),
        None => Ok(None),
    }
}
fn remember(registry: &mut Value, id: &str, fp: &str, result: Value) {
    if !registry["receipts"].is_array() {
        registry["receipts"] = json!([])
    }
    let receipts = registry["receipts"].as_array_mut().unwrap();
    receipts.push(json!({"requestId":id,"fingerprint":fp,"result":result}));
    if receipts.len() > 32 {
        receipts.drain(..receipts.len() - 32);
    }
}
pub(super) async fn persist(
    tx: &mut Transaction<'_, Postgres>,
    id: &str,
    registry: &Value,
    changed: bool,
) -> Result<(), ApiError> {
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{cloudPreviews}',$2),revision=revision+CASE WHEN $3 THEN 1 ELSE 0 END,updated_at=CASE WHEN $3 THEN GREATEST(updated_at+1,$4) ELSE updated_at END WHERE workspace_id=$1").bind(id).bind(registry).bind(changed).bind(chrono::Utc::now().timestamp_millis()).execute(&mut **tx).await?;
    Ok(())
}
fn configure(registry: &mut Value, service: &str, r: &ConfigureRequest) -> Result<(), ApiError> {
    uuid(&r.request_id)?;
    uuid(service)?;
    if r.start_command.trim().is_empty()
        || r.start_command.len() > 4096
        || r.start_command.chars().any(char::is_control)
        || r.relative_cwd.len() > 512
        || (!r.relative_cwd.is_empty()
            && r.relative_cwd != "."
            && !crate::publications::valid_path(&r.relative_cwd))
    {
        return Err(ApiError::bad_request("invalid_preview_configuration"));
    }
    if registry["revision"].as_i64() != Some(r.expected_revision) {
        return Err(ApiError::conflict("preview_revision_conflict"));
    }
    let selected = registry["services"]
        .as_array_mut()
        .and_then(|v| v.iter_mut().find(|s| s["id"] == service))
        .ok_or_else(|| ApiError::not_found("preview_service_not_found"))?;
    selected["startCommand"] = json!(r.start_command);
    selected["relativeCwd"] = json!(r.relative_cwd);
    selected["disabled"] = json!(false);
    selected["revision"] = json!(selected["revision"].as_i64().unwrap_or(1) + 1);
    registry["revision"] = json!(r.expected_revision + 1);
    Ok(())
}
impl RuntimeControl {
    pub async fn preview_list(&self, id: &str, access: &Access) -> Result<Value, ApiError> {
        self.scope_access(id, Some(&access.actor.account_id), false)
            .await?;
        let mut tx = self.pool.begin().await?;
        let (row, _, _) = locked_workspace(&mut tx, id).await?;
        authorize(&row, access, false)?;
        let result = view(&row, &registry(&row), false);
        tx.commit().await?;
        Ok(result)
    }
    pub async fn preview_configure(
        &self,
        id: &str,
        service: &str,
        access: &Access,
        r: ConfigureRequest,
    ) -> Result<Value, ApiError> {
        self.scope_access(id, Some(&access.actor.account_id), true)
            .await?;
        let mut tx = self.pool.begin().await?;
        let (row, _, _) = locked_workspace(&mut tx, id).await?;
        authorize(&row, access, true)?;
        let mut reg = registry(&row);
        let fp = fingerprint("configure", Some(service), &r)?;
        if let Some(result) = replay(&reg, &r.request_id, &fp)? {
            tx.commit().await?;
            return Ok(result);
        }
        configure(&mut reg, service, &r)?;
        let result = view(&row, &reg, false);
        remember(&mut reg, &r.request_id, &fp, result.clone());
        persist(&mut tx, id, &reg, true).await?;
        self.record_activity_tx(&mut tx, &row, chrono::Utc::now().timestamp_millis(), false)
            .await?;
        tx.commit().await?;
        Ok(result)
    }
    pub async fn preview_runtime_configure(
        &self,
        id: &str,
        credential: &str,
        r: RuntimeConfigureRequest,
    ) -> Result<Value, ApiError> {
        let service_id = r.service_id;
        let r = ConfigureRequest {
            request_id: r.request_id,
            expected_revision: r.expected_revision,
            start_command: r.start_command,
            relative_cwd: r.relative_cwd,
        };
        self.runtime_scope_access(id, credential, chrono::Utc::now().timestamp_millis())
            .await?;
        let mut tx = self.pool.begin().await?;
        let (row, _, _) = locked_workspace(&mut tx, id).await?;
        previews::authenticate(&row, credential, chrono::Utc::now().timestamp_millis())?;
        let mut reg = registry(&row);
        let fp = fingerprint("configure", Some(&service_id), &r)?;
        if let Some(result) = replay(&reg, &r.request_id, &fp)? {
            tx.commit().await?;
            return Ok(result);
        }
        configure(&mut reg, &service_id, &r)?;
        let result = view(&row, &reg, false);
        remember(&mut reg, &r.request_id, &fp, result.clone());
        persist(&mut tx, id, &reg, true).await?;
        self.record_activity_tx(&mut tx, &row, chrono::Utc::now().timestamp_millis(), false)
            .await?;
        tx.commit().await?;
        Ok(result)
    }
    pub async fn preview_startup(&self, id: &str, credential: &str) -> Result<Value, ApiError> {
        self.runtime_scope_access(id, credential, chrono::Utc::now().timestamp_millis())
            .await?;
        let mut tx = self.pool.begin().await?;
        let (row, _, _) = locked_workspace(&mut tx, id).await?;
        previews::authenticate(&row, credential, chrono::Utc::now().timestamp_millis())?;
        let result = view(&row, &registry(&row), true);
        tx.commit().await?;
        Ok(result)
    }
    pub async fn preview_access(
        &self,
        id: &str,
        access: &Access,
        r: AccessRequest,
    ) -> Result<Value, ApiError> {
        uuid(&r.request_id)?;
        if r.recipients.len() > 64
            || r.recipients.iter().any(|s| {
                s.is_empty()
                    || s.len() > 128
                    || !s
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            })
        {
            return Err(ApiError::bad_request("invalid_preview_recipients"));
        }
        self.scope_access(id, Some(&access.actor.account_id), true)
            .await?;
        let mut tx = self.pool.begin().await?;
        let (row, _, _) = locked_workspace(&mut tx, id).await?;
        authorize(&row, access, true)?;
        let mut reg = registry(&row);
        let fp = fingerprint("access", None, &r)?;
        if let Some(result) = replay(&reg, &r.request_id, &fp)? {
            tx.commit().await?;
            return Ok(result);
        }
        if reg["revision"].as_i64() != Some(r.expected_revision) {
            return Err(ApiError::conflict("preview_revision_conflict"));
        }
        let mut recipients = r.recipients.clone();
        recipients.sort();
        recipients.dedup();
        reg["recipients"] = json!(recipients);
        if let Some(revoked) = r.revoked {
            reg["revoked"] = json!(revoked);
        }
        reg["revision"] = json!(r.expected_revision + 1);
        let result = view(&row, &reg, false);
        remember(&mut reg, &r.request_id, &fp, result.clone());
        persist(&mut tx, id, &reg, true).await?;
        tx.commit().await?;
        self.preview_cache
            .lock()
            .map_err(|_| ApiError::unavailable("cloud_previews_unavailable"))?
            .remove(id);
        Ok(result)
    }
    pub async fn preview_stop(
        &self,
        id: &str,
        service: &str,
        access: &Access,
        r: StopRequest,
    ) -> Result<Value, ApiError> {
        uuid(&r.request_id)?;
        uuid(service)?;
        self.scope_access(id, Some(&access.actor.account_id), true)
            .await?;
        let mut tx = self.pool.begin().await?;
        let (row, _, _) = locked_workspace(&mut tx, id).await?;
        authorize(&row, access, true)?;
        let mut reg = registry(&row);
        let fp = fingerprint("stop", Some(service), &r)?;
        if let Some(result) = replay(&reg, &r.request_id, &fp)? {
            tx.commit().await?;
            return Ok(result);
        }
        if reg["revision"].as_i64() != Some(r.expected_revision) {
            return Err(ApiError::conflict("preview_revision_conflict"));
        }
        let selected = reg["services"]
            .as_array_mut()
            .and_then(|v| v.iter_mut().find(|s| s["id"] == service))
            .ok_or_else(|| ApiError::not_found("preview_service_not_found"))?;
        selected["disabled"] = json!(true);
        selected["revision"] = json!(selected["revision"].as_i64().unwrap_or(1) + 1);
        reg["revision"] = json!(r.expected_revision + 1);
        let result = view(&row, &reg, false);
        remember(&mut reg, &r.request_id, &fp, result.clone());
        persist(&mut tx, id, &reg, true).await?;
        tx.commit().await?;
        self.preview_cache
            .lock()
            .map_err(|_| ApiError::unavailable("cloud_previews_unavailable"))?
            .remove(id);
        Ok(result)
    }
    pub async fn preview_wake(
        &self,
        id: &str,
        service: &str,
        access: &Access,
        request: &str,
    ) -> Result<Value, ApiError> {
        uuid(request)?;
        uuid(service)?;
        self.scope_access(id, Some(&access.actor.account_id), true)
            .await?;
        let mut tx = self.pool.begin().await?;
        let (row, _, _) = locked_workspace(&mut tx, id).await?;
        authorize(&row, access, true)?;
        let mut reg = registry(&row);
        let fp = fingerprint("wake", Some(service), &request)?;
        if replay(&reg, request, &fp)?.is_none() {
            if reg["revoked"] == true {
                return Err(ApiError::forbidden("cloud_previews_revoked"));
            }
            let selected = reg["services"]
                .as_array_mut()
                .and_then(|v| v.iter_mut().find(|s| s["id"] == service))
                .ok_or_else(|| ApiError::not_found("preview_service_not_found"))?;
            let disabled = selected["disabled"] == true;
            if disabled {
                selected["disabled"] = json!(false);
                selected["revision"] = json!(selected["revision"].as_i64().unwrap_or(1) + 1);
                reg["revision"] = json!(reg["revision"].as_i64().unwrap_or(1) + 1);
            }
            let result = view(&row, &reg, false);
            remember(&mut reg, request, &fp, result);
            persist(&mut tx, id, &reg, true).await?;
            self.record_activity_tx(&mut tx, &row, chrono::Utc::now().timestamp_millis(), false)
                .await?;
        }
        tx.commit().await?;
        self.lifecycle_action(
            id,
            access,
            zuse_protocol::cloud_lifecycle::Action::Resume,
            Some(request),
            chrono::Utc::now().timestamp_millis(),
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_reject_unknown_fields_unsafe_directories_and_unknown_services() {
        let id = uuid::Uuid::new_v4().to_string();
        let mut registry = json!({"revision":1,"services":[{"id":id,"revision":1}]});
        let mut request = ConfigureRequest {
            request_id: uuid::Uuid::new_v4().to_string(),
            expected_revision: 1,
            start_command: "bun run dev".into(),
            relative_cwd: "/absolute".into(),
        };
        assert!(configure(&mut registry, &id, &request).is_err());
        request.relative_cwd = "apps/web".into();
        assert!(configure(&mut registry, &uuid::Uuid::new_v4().to_string(), &request).is_err());
        assert!(configure(&mut registry, &id, &request).is_ok());
        assert_eq!(registry["revision"], 2);
        assert!(serde_json::from_value::<RuntimeConfigureRequest>(json!({"serviceId":id,"requestId":request.request_id,"expectedRevision":1,"startCommand":"bun run dev","relativeCwd":".","owner":"forged"})).is_err());
        assert!(serde_json::from_value::<RuntimeConfigureRequest>(json!({"serviceId":id,"requestId":request.request_id,"expectedRevision":1,"startCommand":"bun run dev","relativeCwd":"."})).is_ok());
    }
}
