//! Runtime-authenticated provisioning; provider credentials never leave the authority.
use super::*;
use zuse_protocol::cloud_previews::{ProvisionRequest, ProvisionResponse, ServiceGrant};

#[derive(Clone)]
pub(super) struct Cached {
    binding: Value,
    expires_at: i64,
    services: Vec<(String, u16, crate::tunnels::Allocation)>,
}

fn merge_cached(
    cached: Option<&Cached>,
    binding: Value,
    now: i64,
    allocations: Vec<(String, u16, crate::tunnels::Allocation)>,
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
        expires_at: cached.map(|c| c.expires_at).unwrap_or(now + 300_000),
        services,
    }
}

fn validate(request: &ProvisionRequest) -> Result<(), ApiError> {
    let mut ids = std::collections::HashSet::new();
    if request.services.len() > 8
        || request.services.iter().any(|service| {
            uuid::Uuid::parse_str(&service.id).is_err()
                || !ids.insert(service.id.clone())
                || service.name.trim().is_empty()
                || service.name.len() > 128
                || service.name.chars().any(char::is_control)
                || service.app_port < 1024
                || matches!(service.app_port, 7331 | 27665 | 27666 | 27667)
                || service.port < 1024
                || matches!(service.port, 7331 | 27665 | 27666 | 27667)
        })
    {
        return Err(ApiError::bad_request("invalid_cloud_previews"));
    }
    Ok(())
}
pub(super) fn authenticate(row: &Value, credential: &str, now: i64) -> Result<(), ApiError> {
    super::mailbox::runtime_auth(row, credential, now)?;
    let config = &row["request_config"];
    if blocked(row)
        || row["desired_state"] != "ready"
        || config["runtimeGeneration"]
            .as_i64()
            .is_none_or(|value| value <= 0)
        || config["gatewayEpoch"]
            .as_i64()
            .is_none_or(|value| value <= 0)
        || config["rustRuntimeStorage"]["storageIncarnationId"]
            .as_str()
            .is_none_or(|value| value.is_empty() || value.len() > 128)
    {
        return Err(ApiError::unauthorized("workspace_runtime_fenced"));
    }
    Ok(())
}
fn binding(row: &Value) -> Value {
    json!([
        row["account_id"],
        row["request_config"]["runtimeGeneration"],
        row["request_config"]["gatewayEpoch"],
        row["request_config"]["rustRuntimeStorage"]["storageIncarnationId"]
    ])
}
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
fn check_registry(row: &Value, request: &ProvisionRequest) -> Result<(), ApiError> {
    let registry = super::preview_controls::registry(row);
    if registry["revoked"] == true {
        return Err(ApiError::forbidden("cloud_previews_revoked"));
    }
    let mut ids = registry["services"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s["id"].as_str().map(str::to_owned))
        .collect::<std::collections::HashSet<_>>();
    for service in &request.services {
        if registry["services"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|s| s["id"] == service.id && s["disabled"] == true)
        {
            return Err(ApiError::forbidden("cloud_preview_stopped"));
        }
        ids.insert(service.id.clone());
    }
    if ids.len() > 8 {
        return Err(ApiError::conflict("cloud_preview_service_limit"));
    }
    Ok(())
}
impl RuntimeControl {
    pub(super) async fn preview_row(&self, id: &str, credential: &str) -> Result<Value, ApiError> {
        self.runtime_scope_access(id, credential, chrono::Utc::now().timestamp_millis())
            .await?;
        let mut tx = self.pool.begin().await?;
        let (row, _, _) = locked_workspace(&mut tx, id).await?;
        authenticate(&row, credential, chrono::Utc::now().timestamp_millis())?;
        tx.commit().await?;
        Ok(row)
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
        let provider = self
            .preview_provider
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("cloud_previews_disabled"))?;
        let mut row = self.preview_row(id, credential).await?;
        let mut subjects = self.preview_subjects(&row).await?;
        check_registry(&row, &request)?;
        let mut initial_binding = context_binding(&row, &subjects);
        let mut cached = self.cached_previews(id, &initial_binding)?;
        let cache_hit = request.services.iter().all(|service| {
            cached.as_ref().is_some_and(|c| {
                c.services.iter().any(|(key, port, allocation)| {
                    key == &service.id
                        && *port == service.port
                        && allocation
                            .access
                            .as_ref()
                            .is_some_and(|a| a.subjects == subjects)
                })
            })
        });
        let (_permit, gate) = if cache_hit {
            (None, None)
        } else {
            let permit = self
                .preview_gate
                .acquire()
                .await
                .map_err(|_| ApiError::unavailable("cloud_previews_unavailable"))?;
            use sqlx::Connection;
            let mut gate = sqlx::PgConnection::connect_with(&self.pool.connect_options()).await?;
            sqlx::query("SET statement_timeout = '30s'")
                .execute(&mut gate)
                .await?;
            sqlx::query("SELECT pg_advisory_lock(hashtextextended($1,37012))")
                .bind(id)
                .execute(&mut gate)
                .await?;
            row = self.preview_row(id, credential).await?;
            subjects = self.preview_subjects(&row).await?;
            check_registry(&row, &request)?;
            initial_binding = context_binding(&row, &subjects);
            cached = self.cached_previews(id, &initial_binding)?;
            (Some(permit), Some(gate))
        };
        let owner = required(&row, "account_id")?;
        let fingerprint = format!("{:x}", Sha256::digest(binding(&row).to_string().as_bytes()));
        let mut allocations = Vec::new();
        let mut services = Vec::new();
        for service in &request.services {
            let allocation = match cached.as_ref().and_then(|c| {
                c.services.iter().find(|(key, port, allocation)| {
                    key == &service.id
                        && *port == service.port
                        && allocation
                            .access
                            .as_ref()
                            .is_some_and(|a| a.subjects == subjects)
                })
            }) {
                Some((_, _, a)) => a.clone(),
                None => {
                    provider
                        .provision_subjects(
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
            services.push(ServiceGrant {
                id: service.id.clone(),
                url: format!("https://{}", allocation.hostname),
                connector_token: allocation.connector_token.to_string(),
                access: allocation.access.clone(),
            });
            allocations.push((service.id.clone(), service.port, allocation));
        }
        // Membership can change while provider HTTPS is in flight. Refresh outside
        // the row transaction and refuse stale policy before granting a new lease.
        let observed = self.preview_row(id, credential).await?;
        let observed_subjects = self.preview_subjects(&observed).await?;
        if context_binding(&observed, &observed_subjects) != initial_binding {
            return Err(ApiError::conflict("cloud_previews_authority_changed"));
        }
        let mut tx = self.pool.begin().await?;
        let (current, _, _) = locked_workspace(&mut tx, id).await?;
        let now = chrono::Utc::now().timestamp_millis();
        authenticate(&current, credential, now)?;
        if context_binding(&current, &observed_subjects) != initial_binding {
            return Err(ApiError::conflict("cloud_previews_authority_changed"));
        }
        check_registry(&current, &request)?;
        let mut reg = super::preview_controls::registry(&current);
        let mut changed = false;
        let mut activity = reg["lastActiveAt"].as_i64().unwrap_or(0);
        if !reg["services"].is_array() {
            reg["services"] = json!([])
        }
        for (service, grant) in request.services.iter().zip(&services) {
            let list = reg["services"].as_array_mut().unwrap();
            let index = if let Some(index) = list.iter().position(|s| s["id"] == service.id) {
                index
            } else {
                list.push(json!({"id":service.id,"revision":1,"disabled":false}));
                changed = true;
                list.len() - 1
            };
            let record = &mut list[index];
            if record["name"] != service.name
                || record["url"] != grant.url
                || record["port"] != service.app_port
            {
                record["revision"] = json!(record["revision"].as_i64().unwrap_or(1) + 1);
                changed = true;
            }
            record["name"] = json!(service.name);
            record["url"] = json!(grant.url);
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
        if changed {
            reg["revision"] = json!(reg["revision"].as_i64().unwrap_or(1) + 1)
        }
        if activity > reg["lastActiveAt"].as_i64().unwrap_or(0) {
            reg["lastActiveAt"] = json!(activity);
            self.record_activity_tx(&mut tx, &current, activity, false)
                .await?;
        }
        super::preview_controls::persist(&mut tx, id, &reg, changed).await?;
        let lease_expires_at = (now + 60000).min(
            current["request_config"]["runtimeCredentialExpiresAtMs"]
                .as_i64()
                .unwrap_or(0),
        );
        let mut cache_row = current.clone();
        cache_row["request_config"]["cloudPreviews"] = reg;
        let final_binding = context_binding(&cache_row, &subjects);
        tx.commit().await?;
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
                merge_cached(cached.as_ref(), final_binding, now, allocations),
            );
        }
        drop(cache);
        drop(gate);
        Ok(ProvisionResponse {
            services,
            lease_expires_at,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use zuse_protocol::cloud_previews::ServiceRequest;
    fn allocation() -> crate::tunnels::Allocation {
        crate::tunnels::Allocation {
            hostname: "preview.example".into(),
            tunnel_id: "tunnel".into(),
            dns_record_id: "dns".into(),
            connector_token: zeroize::Zeroizing::new("synthetic".into()),
            access: None,
        }
    }
    #[test]
    fn independent_services_keep_their_cached_grants_and_expiry() {
        let binding = json!(["owner", 1, 1, "disk"]);
        let first = merge_cached(
            None,
            binding.clone(),
            1000,
            vec![("first".into(), 41000, allocation())],
        );
        let second = merge_cached(
            Some(&first),
            binding.clone(),
            2000,
            vec![("second".into(), 42000, allocation())],
        );
        assert_eq!(second.services.len(), 2);
        assert_eq!(second.expires_at, first.expires_at);
        let replaced = merge_cached(
            Some(&second),
            binding.clone(),
            3000,
            vec![("first".into(), 43000, allocation())],
        );
        assert_eq!(replaced.services.len(), 2);
        assert!(
            replaced
                .services
                .iter()
                .any(|(id, port, _)| id == "first" && *port == 43000)
        );
        let bounded = merge_cached(
            Some(&replaced),
            binding,
            4000,
            (0..10)
                .map(|id| (format!("service-{id}"), 44000, allocation()))
                .collect(),
        );
        assert_eq!(bounded.services.len(), 8);
        assert_eq!(bounded.services.last().unwrap().0, "service-9");
    }
    #[test]
    fn rejects_control_ports_duplicate_services_and_unbounded_names() {
        let service = ServiceRequest {
            id: uuid::Uuid::new_v4().to_string(),
            name: "App".into(),
            port: 41000,
            app_port: 5173,
            active_at: None,
        };
        assert!(
            validate(&ProvisionRequest {
                services: vec![service.clone()]
            })
            .is_ok()
        );
        assert!(
            validate(&ProvisionRequest {
                services: vec![service.clone(), service.clone()]
            })
            .is_err()
        );
        for port in [0, 80, 7331, 27665, 27666, 27667] {
            let mut service = service.clone();
            service.port = port;
            assert!(
                validate(&ProvisionRequest {
                    services: vec![service]
                })
                .is_err()
            );
        }
        let mut bad = service;
        bad.name = "x".repeat(129);
        assert!(
            validate(&ProvisionRequest {
                services: vec![bad]
            })
            .is_err()
        );
        assert!(
            serde_json::from_value::<ProvisionRequest>(json!({"services":[],"owner":"someone"}))
                .is_err()
        );
    }
    #[test]
    fn authentication_fences_expiry_generation_owner_and_lifecycle() {
        let row = json!({"workspace_id":"workspace","account_id":"user-owner","state":"ready","desired_state":"ready","runtime_credential_hash":hash("credential"),"request_config":{"runtimeRpcProtocol":zuse_protocol::cloud_gateway::RUST_RPC,"runtimeGeneration":2,"gatewayEpoch":3,"runtimeBootstrapReceipt":{"workspaceId":"workspace","generation":2,"gatewayEpoch":3},"runtimeCredentialExpiresAtMs":2000,"rustRuntimeStorage":{"storageIncarnationId":"disk"}}});
        assert!(authenticate(&row, "credential", 1000).is_ok());
        assert!(authenticate(&row, "wrong", 1000).is_err());
        assert!(authenticate(&row, "credential", 2000).is_err());
        for field in ["runtimeGeneration", "gatewayEpoch"] {
            let mut changed = row.clone();
            changed["request_config"][field] = json!(9);
            assert!(authenticate(&changed, "credential", 1000).is_err());
        }
        let mut changed = row.clone();
        changed["request_config"]["rustRuntimeStorage"] = Value::Null;
        assert!(authenticate(&changed, "credential", 1000).is_err());
        let mut changed = row.clone();
        changed["account_id"] = json!("organization:org");
        assert!(authenticate(&changed, "credential", 1000).is_ok());
        let mut changed = row.clone();
        changed["desired_state"] = json!("paused");
        assert!(authenticate(&changed, "credential", 1000).is_err());
        let mut changed = row;
        changed["state"] = json!("archiving");
        assert!(authenticate(&changed, "credential", 1000).is_err());
    }
    #[test]
    fn binding_changes_on_generation_epoch_storage_and_owner() {
        let row = json!({"account_id":"owner","request_config":{"runtimeGeneration":1,"gatewayEpoch":1,"rustRuntimeStorage":{"storageIncarnationId":"disk"}}});
        for field in ["runtimeGeneration", "gatewayEpoch"] {
            let mut changed = row.clone();
            changed["request_config"][field] = json!(2);
            assert_ne!(binding(&row), binding(&changed));
        }
        let mut changed = row.clone();
        changed["request_config"]["rustRuntimeStorage"]["storageIncarnationId"] = json!("other");
        assert_ne!(binding(&row), binding(&changed));
        let mut changed = row.clone();
        changed["account_id"] = json!("other");
        assert_ne!(binding(&row), binding(&changed));
    }
}

#[cfg(test)]
mod registry_tests {
    use super::*;
    use zuse_protocol::cloud_previews::ServiceRequest;
    #[test]
    fn persistent_service_quota_and_acl_binding_cannot_be_bypassed_by_new_calls() {
        let ids = (0..8)
            .map(|_| uuid::Uuid::new_v4().to_string())
            .collect::<Vec<_>>();
        let mut row = json!({"account_id":"user-owner","request_config":{"cloudPreviews":{"revision":1,"services":ids.iter().map(|id|json!({"id":id})).collect::<Vec<_>>()}}});
        let mut request = ProvisionRequest {
            services: vec![ServiceRequest {
                id: uuid::Uuid::new_v4().to_string(),
                name: "New".into(),
                port: 41000,
                app_port: 5173,
                active_at: None,
            }],
        };
        assert_eq!(
            check_registry(&row, &request).unwrap_err().code,
            "cloud_preview_service_limit"
        );
        request.services[0].id = ids[0].clone();
        assert!(check_registry(&row, &request).is_ok());
        row["request_config"]["cloudPreviews"]["services"][0]["disabled"] = json!(true);
        assert_eq!(
            check_registry(&row, &request).unwrap_err().code,
            "cloud_preview_stopped"
        );
        let before = context_binding(&row, &["user-owner".into()]);
        assert_ne!(
            before,
            context_binding(&row, &["user-owner".into(), "user-invited".into()])
        );
        row["request_config"]["cloudPreviews"]["revision"] = json!(2);
        assert_eq!(before, context_binding(&row, &["user-owner".into()]));
        row["request_config"]["cloudPreviews"]["revoked"] = json!(true);
        assert_ne!(before, context_binding(&row, &["user-owner".into()]));
        row["request_config"]["cloudPreviews"]["revoked"] = Value::Null;
        row["request_config"]["sharingPolicy"] = json!({"revision":2});
        assert_ne!(before, context_binding(&row, &["user-owner".into()]));
    }
}
