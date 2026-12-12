//! Protected cloud previews: runtime-authenticated provisioning, where provider
//! credentials never leave the authority, and durable per-workspace settings.
//! Listing settings never changes computer activity or wakes a computer.
use super::publications::{account_id, canonical_id, valid_path};
use super::*;
use crate::{
    access::{Access, Permission},
    tunnels::Allocation,
};
use zuse_protocol::cloud_previews::{
    ProvisionRequest, ProvisionResponse, ServiceGrant, ServiceRequest,
};

#[derive(Clone)]
pub(super) struct Cached {
    binding: Value,
    expires_at: i64,
    services: Vec<(String, u16, Allocation)>,
}
impl Cached {
    fn grant(&self, service: &ServiceRequest) -> Option<&Allocation> {
        self.services
            .iter()
            .find(|(id, port, _)| id == &service.id && *port == service.port)
            .map(|(_, _, allocation)| allocation)
    }
    fn merge(
        cached: Option<&Cached>,
        binding: Value,
        now: i64,
        allocations: Vec<(String, u16, Allocation)>,
    ) -> Cached {
        let mut services = cached.map(|c| c.services.clone()).unwrap_or_default();
        for allocation in allocations {
            services.retain(|(id, _, _)| id != &allocation.0);
            services.push(allocation);
        }
        // At most eight current listeners are advertised by one runtime. Keep the
        // newest records if successive process restarts introduced other service IDs.
        if services.len() > 8 {
            services.drain(..services.len() - 8);
        }
        Cached {
            binding,
            expires_at: cached.map_or(now + 300_000, |c| c.expires_at),
            services,
        }
    }
}

fn listener_port(port: u16) -> bool {
    port >= 1024 && !matches!(port, 7331 | 27665 | 27666 | 27667)
}
fn validate(request: &ProvisionRequest) -> Result<(), ApiError> {
    let mut ids = std::collections::HashSet::new();
    if request.services.len() > 8
        || !request.services.iter().all(|service| {
            uuid::Uuid::parse_str(&service.id).is_ok()
                && ids.insert(&service.id)
                && !service.name.trim().is_empty()
                && service.name.len() <= 128
                && !service.name.chars().any(char::is_control)
                && listener_port(service.app_port)
                && listener_port(service.port)
        })
    {
        return Err(ApiError::bad_request("invalid_cloud_previews"));
    }
    Ok(())
}
/// The runtime incarnation a tunnel is bound to.
fn binding(row: &Value) -> Value {
    json!([
        row["account_id"],
        row["request_config"]["runtimeGeneration"],
        row["request_config"]["gatewayEpoch"],
        row["request_config"]["rustRuntimeStorage"]["storageIncarnationId"]
    ])
}
/// Everything a cached grant depends on: a change here needs new Access rules.
fn context_binding(row: &Value, subjects: &[String]) -> Value {
    json!([
        binding(row),
        subjects,
        row["request_config"]["sharingPolicy"],
        row["request_config"]["cloudPreviews"]["revoked"]
            .as_bool()
            .unwrap_or(false)
    ])
}
fn registry(row: &Value) -> Value {
    let existing = &row["request_config"]["cloudPreviews"];
    if existing.is_object() {
        existing.clone()
    } else {
        json!({"revision":1,"recipients":[],"revoked":false,"services":[],"receipts":[]})
    }
}
fn check_registry(registry: &Value, request: &ProvisionRequest) -> Result<(), ApiError> {
    if registry["revoked"] == true {
        return Err(ApiError::forbidden("cloud_previews_revoked"));
    }
    let known = registry["services"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    if request.services.iter().any(|s| {
        known
            .iter()
            .any(|k| k["id"] == s.id && k["disabled"] == true)
    }) {
        return Err(ApiError::forbidden("cloud_preview_stopped"));
    }
    let ids = known
        .iter()
        .filter_map(|s| s["id"].as_str())
        .chain(request.services.iter().map(|s| s.id.as_str()))
        .collect::<std::collections::HashSet<_>>();
    if ids.len() > 8 {
        return Err(ApiError::conflict("cloud_preview_service_limit"));
    }
    Ok(())
}
async fn persist(
    tx: &mut Transaction<'_, Postgres>,
    id: &str,
    registry: &Value,
    changed: bool,
) -> Result<(), ApiError> {
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{cloudPreviews}',$2),revision=revision+CASE WHEN $3 THEN 1 ELSE 0 END,updated_at=CASE WHEN $3 THEN GREATEST(updated_at+1,$4) ELSE updated_at END WHERE workspace_id=$1").bind(id).bind(registry).bind(changed).bind(chrono::Utc::now().timestamp_millis()).execute(&mut **tx).await?;
    Ok(())
}

impl RuntimeControl {
    /// Everyone who may open the workspace's previews right now: its owner or
    /// the organization members its sharing policy admits, plus invited people.
    pub(super) async fn preview_subjects(&self, row: &Value) -> Result<Vec<String>, ApiError> {
        let owner = required(row, "account_id")?;
        let mut subjects = Vec::new();
        if let Some(org) = owner.strip_prefix("organization:") {
            let authority = self
                .scope_authority
                .get()
                .ok_or_else(|| ApiError::forbidden("workspace_scope_authority_required"))?;
            if !authority.organizations.iter().any(|s| s == org) {
                return Err(ApiError::forbidden("organization_workspaces_disabled"));
            }
            for member in authority.identity.organization_members(org).await? {
                if member.status != "active" || member.organization_id != org {
                    continue;
                }
                let access = Access {
                    actor: crate::auth::Principal {
                        account_id: member.user_id.clone(),
                    },
                    scope: crate::access::Scope::Organization {
                        organization_id: org.into(),
                    },
                    owner_id: owner.into(),
                    membership: Some(member),
                };
                if access
                    .workspace_permission(owner, &row["request_config"])
                    .is_ok()
                {
                    subjects.push(access.actor.account_id)
                }
            }
        } else {
            subjects.push(owner.to_owned())
        }
        if let Some(recipients) = row["request_config"]["cloudPreviews"]["recipients"].as_array() {
            subjects.extend(
                recipients
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_owned)),
            );
        }
        subjects.sort();
        subjects.dedup();
        let deleted = crate::account_deletion::deleted(
            &mut *self.pool.acquire().await?,
            &subjects.iter().map(String::as_str).collect::<Vec<_>>(),
        )
        .await?;
        if deleted.iter().any(|d| d == owner) {
            return Err(ApiError::forbidden(crate::account_deletion::DELETED));
        }
        subjects.retain(|s| !deleted.contains(s));
        if subjects.is_empty() || subjects.len() > 128 || !subjects.iter().all(|s| account_id(s)) {
            return Err(ApiError::forbidden("invalid_preview_audience"));
        }
        Ok(subjects)
    }
    fn cached_previews(&self, id: &str, binding: &Value) -> Result<Option<Cached>, ApiError> {
        Ok(self
            .preview_cache
            .lock()
            .map_err(|_| ApiError::unavailable("cloud_previews_unavailable"))?
            .get(id)
            .filter(|cached| {
                &cached.binding == binding
                    && cached.expires_at > chrono::Utc::now().timestamp_millis()
            })
            .cloned())
    }
    pub async fn provision_previews(
        &self,
        id: &str,
        credential: &str,
        request: ProvisionRequest,
    ) -> Result<ProvisionResponse, ApiError> {
        validate(&request)?;
        let provider = self.preview_provider()?;
        // A cache miss serializes this workspace's provider calls, then reads
        // its authority again under that gate.
        let mut gate = None;
        let (row, subjects, initial, cached) = loop {
            let row = self.runtime_workspace(id, credential, false).await?.1;
            let subjects = self.preview_subjects(&row).await?;
            check_registry(&registry(&row), &request)?;
            let initial = context_binding(&row, &subjects);
            let cached = self.cached_previews(id, &initial)?;
            if gate.is_some()
                || request
                    .services
                    .iter()
                    .all(|s| cached.as_ref().is_some_and(|c| c.grant(s).is_some()))
            {
                break (row, subjects, initial, cached);
            }
            let permit = self
                .preview_gate
                .acquire()
                .await
                .map_err(|_| ApiError::unavailable("cloud_previews_unavailable"))?;
            use sqlx::Connection;
            let mut lock = sqlx::PgConnection::connect_with(&self.pool.connect_options()).await?;
            sqlx::query("SET statement_timeout = '30s'")
                .execute(&mut lock)
                .await?;
            sqlx::query("SELECT pg_advisory_lock(hashtextextended($1,37012))")
                .bind(id)
                .execute(&mut lock)
                .await?;
            gate = Some((permit, lock));
        };
        let owner = required(&row, "account_id")?;
        let fingerprint = format!("{:x}", Sha256::digest(binding(&row).to_string().as_bytes()));
        let mut allocations = Vec::new();
        for service in &request.services {
            let allocation = match cached.as_ref().and_then(|c| c.grant(service)) {
                Some(allocation) => allocation.clone(),
                None => {
                    provider
                        .provision(
                            owner,
                            id,
                            &service.id,
                            service.port,
                            &fingerprint,
                            &subjects,
                        )
                        .await?
                }
            };
            allocations.push((service.id.clone(), service.port, allocation));
        }
        // Membership can change while provider HTTPS is in flight. Refresh outside
        // the row transaction and refuse stale policy before granting a new lease.
        let observed = self
            .preview_subjects(&self.runtime_workspace(id, credential, false).await?.1)
            .await?;
        let mut tx = self.pool.begin().await?;
        let (current, _, _) = locked_workspace(&mut tx, id).await?;
        let now = chrono::Utc::now().timestamp_millis();
        authenticate(&current, credential, now)?;
        if context_binding(&current, &observed) != initial {
            return Err(ApiError::conflict("cloud_previews_authority_changed"));
        }
        let mut reg = registry(&current);
        check_registry(&reg, &request)?;
        let mut changed = false;
        let mut activity = reg["lastActiveAt"].as_i64().unwrap_or(0);
        let mut records = reg["services"].as_array().cloned().unwrap_or_default();
        for (service, (_, _, allocation)) in request.services.iter().zip(&allocations) {
            let url = format!("https://{}", allocation.hostname);
            let index = records
                .iter()
                .position(|s| s["id"] == service.id)
                .unwrap_or_else(|| {
                    records.push(json!({"id":service.id,"revision":1,"disabled":false}));
                    changed = true;
                    records.len() - 1
                });
            let record = &mut records[index];
            if record["name"] != service.name
                || record["url"] != url
                || record["port"] != service.app_port
            {
                record["revision"] = json!(record["revision"].as_i64().unwrap_or(1) + 1);
                changed = true;
            }
            record["name"] = json!(service.name);
            record["url"] = json!(url);
            record["port"] = json!(service.app_port);
            record["lastSeenAt"] = json!(now);
            if let Some(at) = service.active_at {
                if at > now + 5000 {
                    return Err(ApiError::bad_request("invalid_preview_activity"));
                }
                if at >= now - 60000 {
                    activity = activity.max(at.min(now))
                }
            }
        }
        reg["services"] = json!(records);
        if changed {
            reg["revision"] = json!(reg["revision"].as_i64().unwrap_or(1) + 1)
        }
        if activity > reg["lastActiveAt"].as_i64().unwrap_or(0) {
            reg["lastActiveAt"] = json!(activity);
            self.record_activity_tx(&mut tx, &current, activity, false)
                .await?;
        }
        persist(&mut tx, id, &reg, changed).await?;
        tx.commit().await?;
        let services = allocations
            .iter()
            .map(|(id, _, allocation)| ServiceGrant {
                id: id.clone(),
                url: format!("https://{}", allocation.hostname),
                connector_token: allocation.connector_token.to_string(),
                access: allocation.access.clone(),
            })
            .collect();
        let mut cache = self
            .preview_cache
            .lock()
            .map_err(|_| ApiError::unavailable("cloud_previews_unavailable"))?;
        cache.retain(|_, v| v.expires_at > now);
        if allocations.is_empty() {
            cache.remove(id);
        } else {
            cache.insert(
                id.into(),
                Cached::merge(cached.as_ref(), initial, now, allocations),
            );
        }
        drop(cache);
        drop(gate);
        Ok(ProvisionResponse {
            services,
            lease_expires_at: (now + 60000).min(
                current["request_config"]["runtimeCredentialExpiresAtMs"]
                    .as_i64()
                    .unwrap_or(0),
            ),
        })
    }
}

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
impl RuntimeConfigureRequest {
    pub fn split(self) -> (String, ConfigureRequest) {
        (
            self.service_id,
            ConfigureRequest {
                request_id: self.request_id,
                expected_revision: self.expected_revision,
                start_command: self.start_command,
                relative_cwd: self.relative_cwd,
            },
        )
    }
}
/// Who changes preview settings: a signed-in person or the computer itself.
pub enum Caller<'a> {
    Person(&'a Access),
    Runtime(&'a str),
}

fn view(row: &Value, registry: &Value, startup: bool) -> Value {
    let current = chrono::Utc::now().timestamp_millis();
    let workspace_state = if row["desired_state"] != "ready" {
        row["desired_state"].as_str().unwrap_or("unavailable")
    } else {
        row["state"].as_str().unwrap_or("unavailable")
    };
    let revoked = registry["revoked"] == true;
    let services = registry["services"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| !startup || (s["disabled"] != true && s["startCommand"].is_string()))
        .map(|s| {
            let mut s = s.clone();
            s["state"] = json!(if revoked || s["disabled"] == true {
                "stopped"
            } else if workspace_state != "ready" {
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
    json!({"workspaceId":row["workspace_id"],"state":workspace_state,"revision":registry["revision"],"recipients":registry["recipients"],"revoked":registry["revoked"],"services":if startup&&revoked{vec![]}else{services}})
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
/// Applies a change made against `expected`, the settings revision it saw.
fn revise(registry: &mut Value, expected: i64) -> Result<(), ApiError> {
    if registry["revision"].as_i64() != Some(expected) {
        return Err(ApiError::conflict("preview_revision_conflict"));
    }
    registry["revision"] = json!(expected + 1);
    Ok(())
}
fn bump(value: &mut Value) {
    value["revision"] = json!(value["revision"].as_i64().unwrap_or(1) + 1);
}
fn service<'a>(registry: &'a mut Value, id: &str) -> Result<&'a mut Value, ApiError> {
    registry["services"]
        .as_array_mut()
        .and_then(|v| v.iter_mut().find(|s| s["id"] == id))
        .ok_or_else(|| ApiError::not_found("preview_service_not_found"))
}
fn configure(registry: &mut Value, id: &str, r: &ConfigureRequest) -> Result<(), ApiError> {
    if r.start_command.trim().is_empty()
        || r.start_command.len() > 4096
        || r.start_command.chars().any(char::is_control)
        || !(r.relative_cwd.is_empty() || r.relative_cwd == "." || valid_path(&r.relative_cwd))
    {
        return Err(ApiError::bad_request("invalid_preview_configuration"));
    }
    revise(registry, r.expected_revision)?;
    let selected = service(registry, id)?;
    selected["startCommand"] = json!(r.start_command);
    selected["relativeCwd"] = json!(r.relative_cwd);
    selected["disabled"] = json!(false);
    bump(selected);
    Ok(())
}
impl RuntimeControl {
    async fn preview_open(
        &self,
        id: &str,
        caller: &Caller<'_>,
        edit: bool,
    ) -> Result<(Transaction<'static, Postgres>, Value), ApiError> {
        let access = match caller {
            Caller::Runtime(credential) => {
                return self.runtime_workspace(id, credential, false).await;
            }
            Caller::Person(access) => access,
        };
        self.scope_access(id, Some(&access.actor.account_id), edit)
            .await?;
        let mut tx = self.pool.begin().await?;
        let (row, _, _) = locked_workspace(&mut tx, id).await?;
        let permission =
            access.workspace_permission(required(&row, "account_id")?, &row["request_config"])?;
        if edit && permission != Permission::Edit {
            return Err(ApiError::forbidden("workspace_access_denied"));
        }
        Ok((tx, row))
    }
    /// Applies one idempotent settings change. A retried request returns the
    /// result it first produced; a different request with its ID is refused.
    async fn preview_update(
        &self,
        id: &str,
        caller: Caller<'_>,
        request_id: &str,
        fingerprint: String,
        activity: bool,
        change: impl FnOnce(&mut Value) -> Result<(), ApiError>,
    ) -> Result<Value, ApiError> {
        if !canonical_id(request_id) {
            return Err(ApiError::bad_request("invalid_preview_request_id"));
        }
        let (mut tx, row) = self.preview_open(id, &caller, true).await?;
        let mut reg = registry(&row);
        match reg["receipts"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|r| r["requestId"] == request_id)
        {
            Some(r) if r["fingerprint"] == fingerprint => return Ok(r["result"].clone()),
            Some(_) => return Err(ApiError::conflict("preview_idempotency_conflict")),
            None => {}
        }
        change(&mut reg)?;
        let result = view(&row, &reg, false);
        if !reg["receipts"].is_array() {
            reg["receipts"] = json!([])
        }
        let receipts = reg["receipts"].as_array_mut().unwrap();
        receipts.push(json!({"requestId":request_id,"fingerprint":fingerprint,"result":result}));
        if receipts.len() > 32 {
            receipts.drain(..receipts.len() - 32);
        }
        persist(&mut tx, id, &reg, true).await?;
        if activity {
            self.record_activity_tx(&mut tx, &row, chrono::Utc::now().timestamp_millis(), false)
                .await?;
        }
        tx.commit().await?;
        Ok(result)
    }
    pub async fn preview_list(&self, id: &str, access: &Access) -> Result<Value, ApiError> {
        let (_tx, row) = self
            .preview_open(id, &Caller::Person(access), false)
            .await?;
        Ok(view(&row, &registry(&row), false))
    }
    pub async fn preview_startup(&self, id: &str, credential: &str) -> Result<Value, ApiError> {
        let (_tx, row) = self.runtime_workspace(id, credential, false).await?;
        Ok(view(&row, &registry(&row), true))
    }
    pub async fn preview_configure(
        &self,
        id: &str,
        service: &str,
        caller: Caller<'_>,
        r: ConfigureRequest,
    ) -> Result<Value, ApiError> {
        let fp = fingerprint("configure", Some(service), &r)?;
        self.preview_update(id, caller, &r.request_id, fp, true, |reg| {
            configure(reg, service, &r)
        })
        .await
    }
    pub async fn preview_access(
        &self,
        id: &str,
        access: &Access,
        r: AccessRequest,
    ) -> Result<Value, ApiError> {
        if r.recipients.len() > 64 || !r.recipients.iter().all(|s| account_id(s)) {
            return Err(ApiError::bad_request("invalid_preview_recipients"));
        }
        let fp = fingerprint("access", None, &r)?;
        self.preview_update(
            id,
            Caller::Person(access),
            &r.request_id,
            fp,
            false,
            |reg| {
                revise(reg, r.expected_revision)?;
                let mut recipients = r.recipients.clone();
                recipients.sort();
                recipients.dedup();
                reg["recipients"] = json!(recipients);
                if let Some(revoked) = r.revoked {
                    reg["revoked"] = json!(revoked);
                }
                Ok(())
            },
        )
        .await
    }
    pub async fn preview_stop(
        &self,
        id: &str,
        service_id: &str,
        access: &Access,
        r: StopRequest,
    ) -> Result<Value, ApiError> {
        let fp = fingerprint("stop", Some(service_id), &r)?;
        self.preview_update(
            id,
            Caller::Person(access),
            &r.request_id,
            fp,
            false,
            |reg| {
                revise(reg, r.expected_revision)?;
                let selected = service(reg, service_id)?;
                selected["disabled"] = json!(true);
                bump(selected);
                Ok(())
            },
        )
        .await
    }
    pub async fn preview_wake(
        &self,
        id: &str,
        service_id: &str,
        access: &Access,
        request: &str,
    ) -> Result<Value, ApiError> {
        let fp = fingerprint("wake", Some(service_id), &request)?;
        self.preview_update(id, Caller::Person(access), request, fp, true, |reg| {
            if reg["revoked"] == true {
                return Err(ApiError::forbidden("cloud_previews_revoked"));
            }
            let selected = service(reg, service_id)?;
            if selected["disabled"] == true {
                selected["disabled"] = json!(false);
                bump(selected);
                bump(reg);
            }
            Ok(())
        })
        .await?;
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
mod tests;
