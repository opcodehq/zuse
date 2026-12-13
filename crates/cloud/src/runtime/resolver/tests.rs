use super::*;
use crate::provider_connections::{
    RotateConnection,
    tests::{Db, FAKE_PLUGINS, connect, connects},
};
use crate::providers::{
    boat::Boat, boxd::Boxd, daytona::Daytona, e2b::E2b, manifest::API_KEY, prized::Prized,
};
use serde_json::json;

/// The eligibility predicates [`Controller`] replaced, kept verbatim so the
/// table below checks it against them.
mod previous {
    use serde_json::Value;
    use zuse_protocol::cloud_computers::ProviderId;

    /// Lifecycle commands (and, with the connection refusal, allocation and
    /// deletion).
    pub fn on_controller(row: &Value) -> bool {
        !(row["provider"] != "boxd"
            && !(row["request_config"]["rustProviderControllerVersion"] == 1
                && ProviderId::ALL
                    .iter()
                    .any(|p| row["provider"] == p.as_str())))
    }
    pub fn allocation_or_deletion(row: &Value) -> bool {
        on_controller(row) && !row["request_config"]["providerConnectionId"].is_string()
    }
    pub fn recovery(row: &Value) -> bool {
        let config = &row["request_config"];
        row["provider"] == "boxd"
            || config["rustProviderControllerVersion"] == 1
                && matches!(row["provider"].as_str(), Some("boat" | "e2b" | "daytona"))
    }
}

fn row(provider: Value, version: Option<Value>, connection: Option<Value>) -> Value {
    let mut config = json!({"computerSizeId":"default"});
    if let Some(version) = version {
        config["rustProviderControllerVersion"] = version;
    }
    if let Some(connection) = connection {
        config["providerConnectionId"] = connection;
    }
    json!({"account_id":"user-a","provider":provider,"request_config":config})
}

#[test]
fn controller_agrees_with_every_previous_predicate() {
    let mut providers: Vec<Value> = ProviderId::ALL.iter().map(|p| json!(p.as_str())).collect();
    providers.extend([
        json!("box"),
        json!("BOXD"),
        json!(""),
        json!(null),
        json!(5),
    ]);
    let versions = [
        None,
        Some(json!(1)),
        Some(json!(0)),
        Some(json!(2)),
        Some(json!("1")),
        Some(json!(1.0)),
        Some(json!(null)),
    ];
    let connections = [
        None,
        Some(json!("pconn_1")),
        Some(json!(7)),
        Some(json!(null)),
    ];
    let mut cases = 0;
    for provider in &providers {
        for version in &versions {
            for connection in &connections {
                let row = row(provider.clone(), version.clone(), connection.clone());
                let controller = Controller::of(&row);
                let case = format!("{row}");
                assert_eq!(
                    controller.provider().is_some(),
                    previous::on_controller(&row),
                    "{case}"
                );
                assert_eq!(
                    controller.managed().is_some(),
                    previous::allocation_or_deletion(&row),
                    "{case}"
                );
                assert_eq!(
                    controller.archive_recovery(),
                    previous::recovery(&row),
                    "{case}"
                );
                if let Some(provider) = controller.provider() {
                    assert_eq!(row["provider"], provider.as_str(), "{case}");
                }
                cases += 1;
            }
        }
    }
    assert_eq!(cases, providers.len() * versions.len() * connections.len());
    // A row without a request_config at all.
    let bare = json!({"provider":"boxd"});
    assert_eq!(Controller::of(&bare), Controller::Managed(ProviderId::Boxd));
    assert_eq!(Controller::of(&json!({})), Controller::Legacy);
}

#[test]
fn controller_names_the_path() {
    use Controller::*;
    let v1 = Some(json!(1));
    let conn = Some(json!("pconn_1"));
    let of = |provider: &str, version: &Option<Value>, connection: &Option<Value>| {
        let row = row(json!(provider), version.clone(), connection.clone());
        // Owned copy of the borrowed id, so the row can drop.
        match Controller::of(&row) {
            Managed(p) => (Some(p), None, false),
            Connection {
                provider,
                connection_id,
            } => (Some(provider), Some(connection_id.to_owned()), true),
            Legacy => (None, None, false),
        }
    };
    // Rows from before the controller version: only the first provider.
    assert_eq!(
        of("boxd", &None, &None),
        (Some(ProviderId::Boxd), None, false)
    );
    for id in [
        ProviderId::Boat,
        ProviderId::E2b,
        ProviderId::Daytona,
        ProviderId::Prized,
    ] {
        assert_eq!(of(id.as_str(), &None, &None), (None, None, false));
        assert_eq!(of(id.as_str(), &v1, &None), (Some(id), None, false));
        assert_eq!(
            of(id.as_str(), &v1, &conn),
            (Some(id), Some("pconn_1".into()), true)
        );
    }
    // A named connection on a legacy row stays legacy.
    assert_eq!(of("e2b", &None, &conn), (None, None, false));
    // Legacy aliases match nothing.
    assert_eq!(of("box", &v1, &None), (None, None, false));
    // Prized runs on the controller but not under archive recovery.
    let prized = row(json!("prized"), v1.clone(), None);
    assert_eq!(Controller::of(&prized), Managed(ProviderId::Prized));
    assert!(!Controller::of(&prized).archive_recovery());
}

fn adapter(id: ProviderId) -> Arc<dyn Provider> {
    let key = || "resolver-test-key".to_owned();
    match id {
        ProviderId::Boxd => Arc::new(Boxd::new(key(), None).unwrap()),
        ProviderId::Boat => Arc::new(Boat::new(key()).unwrap()),
        ProviderId::E2b => Arc::new(E2b::new(key()).unwrap()),
        ProviderId::Daytona => Arc::new(
            Daytona::new(
                key(),
                crate::providers::daytona::SandboxClass::Container,
                None,
            )
            .unwrap(),
        ),
        ProviderId::Prized => Arc::new(Prized::new(key()).unwrap()),
    }
}

#[test]
fn sweep_visits_exactly_the_managed_registry() {
    let sets: [&[ProviderId]; 4] = [
        &[],
        &[ProviderId::Prized, ProviderId::Boxd],
        &[ProviderId::E2b],
        &ProviderId::ALL,
    ];
    for set in sets {
        let mut registry = Registry::default();
        for id in set {
            registry.insert(adapter(*id)).unwrap();
        }
        let swept = Resolver::new(&registry, None).sweep();
        let ids: Vec<_> = swept.iter().map(|s| s.provider).collect();
        assert_eq!(ids, registry.configured_ids(), "{set:?}");
        for s in &swept {
            assert!(Arc::ptr_eq(&s.adapter, &registry.get(s.provider).unwrap()));
        }
    }
}

#[tokio::test]
async fn for_workspace_uses_the_managed_registry_without_a_connection() {
    let mut registry = Registry::default();
    let managed = adapter(ProviderId::E2b);
    registry.insert(managed.clone()).unwrap();
    let resolver = Resolver::new(&registry, None);
    let code = |result: Result<Arc<dyn Provider>, ApiError>| result.err().map(|e| e.code);
    let resolved = resolver
        .for_workspace(&row(json!("e2b"), Some(json!(1)), None))
        .await
        .unwrap();
    assert!(Arc::ptr_eq(&resolved, &managed));
    // Rolling back the flag must not redirect a connection to managed credentials.
    for connection in ["pconn_1", ""] {
        let bound = row(json!("e2b"), Some(json!(1)), Some(json!(connection)));
        assert_eq!(
            code(resolver.for_workspace(&bound).await),
            Some("cloud_provider_connection_unavailable")
        );
    }
    for provider in [json!("boxd"), json!("box"), json!(null)] {
        assert_eq!(
            code(resolver.for_workspace(&row(provider, None, None)).await),
            Some("cloud_provider_not_configured")
        );
    }
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn for_workspace_resolves_only_the_accounts_ready_connection_cached_by_epoch() {
    let db = Db::new().await;
    let connections = db.connections();
    let now = chrono::Utc::now().timestamp_millis();
    let unique = uuid::Uuid::new_v4().simple().to_string();
    let first = format!("lists-first-{unique}");
    let id = connect(&connections, "user-a", &first, now).await;
    let mut registry = Registry::default();
    let managed = FAKE_PLUGINS[0]
        .connect(
            &crate::providers::plugin::ProviderConfig::from_fields(
                &crate::providers::boxd::MANIFEST,
                &[(API_KEY.to_owned(), format!("lists-managed-{unique}"))].into(),
            )
            .unwrap(),
        )
        .unwrap();
    registry.insert(managed.clone()).unwrap();
    let resolver = Resolver::new(&registry, Some(&connections));
    let code = |result: Result<Arc<dyn Provider>, ApiError>| result.err().map(|e| e.code);
    let on = |account: &str, provider: &str, connection: &str| {
        let mut row = row(json!(provider), Some(json!(1)), Some(json!(connection)));
        row["account_id"] = json!(account);
        row
    };
    // Not verified yet: refused, never replaced by the managed adapter.
    assert_eq!(
        code(resolver.for_workspace(&on("user-a", "boxd", &id)).await),
        Some("cloud_provider_connection_not_ready")
    );
    assert!(connections.verify_once(now).await.unwrap());
    let resolved = resolver
        .for_workspace(&on("user-a", "boxd", &id))
        .await
        .unwrap();
    let again = resolver
        .for_workspace(&on("user-a", "boxd", &id))
        .await
        .unwrap();
    assert!(Arc::ptr_eq(&resolved, &again));
    assert!(!Arc::ptr_eq(&resolved, &managed));
    // Verification connected once; resolving connected once more, then cached.
    assert_eq!(connects(&first), 2);
    // Another account's connection is never used.
    assert_eq!(
        code(resolver.for_workspace(&on("user-b", "boxd", &id)).await),
        Some("cloud_provider_connection_not_found")
    );
    assert_eq!(
        code(
            resolver
                .for_workspace(&on("user-a", "boxd", "pconn_missing"))
                .await
        ),
        Some("cloud_provider_connection_not_found")
    );
    // The connection must be of the workspace's provider.
    assert_eq!(
        code(resolver.for_workspace(&on("user-a", "e2b", &id)).await),
        Some("cloud_provider_connection_mismatch")
    );
    // No connection: the managed registry.
    let plain = row(json!("boxd"), Some(json!(1)), None);
    assert!(Arc::ptr_eq(
        &resolver.for_workspace(&plain).await.unwrap(),
        &managed
    ));

    // A new epoch is verified again and builds a new adapter.
    let second = format!("lists-second-{unique}");
    let later = now + 600_000;
    connections
        .rotate(
            "user-a",
            &id,
            RotateConnection {
                fields: [(API_KEY.to_owned(), second.clone())].into(),
                label: None,
            },
            later,
        )
        .await
        .unwrap();
    assert_eq!(
        code(resolver.for_workspace(&on("user-a", "boxd", &id)).await),
        Some("cloud_provider_connection_not_ready")
    );
    assert!(connections.verify_once(later).await.unwrap());
    let rotated = resolver
        .for_workspace(&on("user-a", "boxd", &id))
        .await
        .unwrap();
    assert!(!Arc::ptr_eq(&resolved, &rotated));
    assert_eq!(connects(&second), 2);
    assert_eq!(connects(&first), 2);
    // Another process (no rotation seen there) still keys by epoch.
    let other = db.connections();
    let elsewhere = Resolver::new(&registry, Some(&other));
    let fresh = elsewhere
        .for_workspace(&on("user-a", "boxd", &id))
        .await
        .unwrap();
    assert!(!Arc::ptr_eq(&fresh, &rotated));
    assert_eq!(connects(&second), 3);
    db.run(&format!(
        "UPDATE zuse_rust_provider_connections SET status='failed' WHERE connection_id='{id}'"
    ))
    .await;
    assert_eq!(
        code(elsewhere.for_workspace(&on("user-a", "boxd", &id)).await),
        Some("cloud_provider_connection_not_ready")
    );
    db.close().await;
}
