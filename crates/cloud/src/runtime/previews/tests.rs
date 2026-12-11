use super::*;

fn allocation() -> Allocation {
    Allocation {
        hostname: "preview.example".into(),
        tunnel_id: "tunnel".into(),
        dns_record_id: "dns".into(),
        connector_token: zeroize::Zeroizing::new("synthetic".into()),
        access: None,
    }
}
fn service(id: &str, port: u16) -> ServiceRequest {
    ServiceRequest {
        id: id.into(),
        name: "App".into(),
        port,
        app_port: 5173,
        active_at: None,
    }
}

#[test]
fn independent_services_keep_their_cached_grants_and_expiry() {
    let binding = json!(["owner", 1, 1, "disk"]);
    let first = Cached::merge(
        None,
        binding.clone(),
        1000,
        vec![("first".into(), 41000, allocation())],
    );
    let second = Cached::merge(
        Some(&first),
        binding.clone(),
        2000,
        vec![("second".into(), 42000, allocation())],
    );
    assert_eq!(second.services.len(), 2);
    assert_eq!(second.expires_at, first.expires_at);
    let replaced = Cached::merge(
        Some(&second),
        binding.clone(),
        3000,
        vec![("first".into(), 43000, allocation())],
    );
    assert_eq!(replaced.services.len(), 2);
    assert!(replaced.grant(&service("first", 43000)).is_some());
    assert!(replaced.grant(&service("first", 41000)).is_none());
    let bounded = Cached::merge(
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
    let ok = service(&uuid::Uuid::new_v4().to_string(), 41000);
    assert!(
        validate(&ProvisionRequest {
            services: vec![ok.clone()]
        })
        .is_ok()
    );
    let mut invalid = vec![vec![ok.clone(), ok.clone()]];
    for port in [0, 80, 7331, 27665, 27666, 27667] {
        invalid.push(vec![ServiceRequest { port, ..ok.clone() }]);
    }
    invalid.push(vec![ServiceRequest {
        name: "x".repeat(129),
        ..ok.clone()
    }]);
    for services in invalid {
        assert!(validate(&ProvisionRequest { services }).is_err());
    }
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
    let mut organization = row.clone();
    organization["account_id"] = json!("organization:org");
    assert!(authenticate(&organization, "credential", 1000).is_ok());
    for (pointer, value) in [
        ("/request_config/runtimeGeneration", json!(9)),
        ("/request_config/gatewayEpoch", json!(9)),
        ("/request_config/rustRuntimeStorage", Value::Null),
        ("/desired_state", json!("paused")),
        ("/state", json!("archiving")),
    ] {
        let mut changed = row.clone();
        *changed.pointer_mut(pointer).unwrap() = value;
        assert!(
            authenticate(&changed, "credential", 1000).is_err(),
            "{pointer}"
        );
    }
}

#[test]
fn grants_are_bound_to_the_runtime_audience_and_registry() {
    let row = json!({"account_id":"owner","request_config":{"runtimeGeneration":1,"gatewayEpoch":1,"rustRuntimeStorage":{"storageIncarnationId":"disk"}}});
    for (pointer, value) in [
        ("/request_config/runtimeGeneration", json!(2)),
        ("/request_config/gatewayEpoch", json!(2)),
        (
            "/request_config/rustRuntimeStorage/storageIncarnationId",
            json!("other"),
        ),
        ("/account_id", json!("other")),
    ] {
        let mut changed = row.clone();
        *changed.pointer_mut(pointer).unwrap() = value;
        assert_ne!(binding(&row), binding(&changed), "{pointer}");
    }
    let ids = (0..8)
        .map(|_| uuid::Uuid::new_v4().to_string())
        .collect::<Vec<_>>();
    let mut row = json!({"account_id":"user-owner","request_config":{"cloudPreviews":{"revision":1,"services":ids.iter().map(|id|json!({"id":id})).collect::<Vec<_>>()}}});
    let mut request = ProvisionRequest {
        services: vec![service(&uuid::Uuid::new_v4().to_string(), 41000)],
    };
    let check = |row: &Value, request: &ProvisionRequest| {
        check_registry(&registry(row), request).map_err(|e| e.code)
    };
    assert_eq!(check(&row, &request), Err("cloud_preview_service_limit"));
    request.services[0].id = ids[0].clone();
    assert!(check(&row, &request).is_ok());
    row["request_config"]["cloudPreviews"]["services"][0]["disabled"] = json!(true);
    assert_eq!(check(&row, &request), Err("cloud_preview_stopped"));
    let owner = ["user-owner".to_owned()];
    let before = context_binding(&row, &owner);
    assert_ne!(
        before,
        context_binding(&row, &["user-owner".into(), "user-invited".into()])
    );
    row["request_config"]["cloudPreviews"]["revision"] = json!(2);
    assert_eq!(before, context_binding(&row, &owner));
    row["request_config"]["cloudPreviews"]["revoked"] = json!(true);
    assert_ne!(before, context_binding(&row, &owner));
    assert_eq!(check(&row, &request), Err("cloud_previews_revoked"));
    row["request_config"]["cloudPreviews"]["revoked"] = Value::Null;
    row["request_config"]["sharingPolicy"] = json!({"revision":2});
    assert_ne!(before, context_binding(&row, &owner));
}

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
    registry["revision"] = json!(1);
    assert!(configure(&mut registry, &id, &request).is_ok());
    assert_eq!(registry["revision"], 2);
    assert_eq!(registry["services"][0]["revision"], 2);
    assert_eq!(
        configure(&mut registry, &id, &request).unwrap_err().code,
        "preview_revision_conflict"
    );
    let body = json!({"serviceId":id,"requestId":request.request_id,"expectedRevision":1,"startCommand":"bun run dev","relativeCwd":"."});
    assert!(serde_json::from_value::<RuntimeConfigureRequest>(body.clone()).is_ok());
    let mut forged = body;
    forged["owner"] = json!("forged");
    assert!(serde_json::from_value::<RuntimeConfigureRequest>(forged).is_err());
}
