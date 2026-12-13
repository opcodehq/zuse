use super::*;

/// Generated adapters use the same persisted connections and gateway on every host.
#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn native_plugins_generated_adapters_build_connect_restart_and_remove() {
    use zuse_cloud::plugins::{PluginActor, PluginIdentity};
    use zuse_protocol::plugins::{PluginRequest, PluginTenant, PluginToolRequest};
    let (admin, pool, schema) = fixture().await;
    PluginControl::migrate(&pool, &configuration().key)
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let calls = Arc::new(AtomicUsize::new(0));
    let mutations = calls.clone();
    let expired = Arc::new(AtomicBool::new(false));
    let reject = expired.clone();
    let upstream = Router::new()
        .route(
            "/public",
            get(|| async { Json(json!({"public":true})) }).delete(|| async {
                tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
                Json(json!({"deleted":true}))
            }),
        )
        .route(
            "/health",
            get(|headers: HeaderMap| async move {
                if headers.get("authorization").and_then(|h| h.to_str().ok())
                    == Some("Bearer fixture-secret")
                {
                    StatusCode::OK
                } else {
                    StatusCode::UNAUTHORIZED
                }
            }),
        )
        .route(
            "/reports",
            post(move |headers: HeaderMap, Json(body): Json<Value>| {
                let mutations = mutations.clone();
                let reject = reject.clone();
                async move {
                    if reject.load(Ordering::SeqCst)
                        || headers.get("authorization").and_then(|h| h.to_str().ok())
                            != Some("Bearer fixture-secret")
                    {
                        return StatusCode::UNAUTHORIZED.into_response();
                    }
                    mutations.fetch_add(1, Ordering::SeqCst);
                    Json(json!({"received":body})).into_response()
                }
            }),
        );
    let server = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
    let alice = PluginIdentity {
        tenant: "personal:user-alice".into(),
        subject: "user-alice".into(),
        member: Some("user-alice".into()),
        personal: None,
    };
    let bob = PluginIdentity {
        tenant: "personal:user-bob".into(),
        subject: "user-bob".into(),
        member: Some("user-bob".into()),
        personal: None,
    };
    let host = PluginControl::from_pool(pool.clone(), configuration()).unwrap();
    let adapter = json!({"origin":origin,"healthPath":"/health","apiKeyHeader":"Authorization","tools":[{"name":"create_report","description":"Create a report","method":"POST","path":"/reports","readOnly":false,"parameters":{"title":{"kind":"string","location":"body","required":true}}}],"fixtures":[{"tool":"create_report","arguments":{"title":"A"},"expected":{"url":format!("{origin}/reports"),"method":"POST","body":"{\"title\":\"A\"}"}}]});
    let create = json!({"action":"createAdapter","name":"Reports","adapter":adapter});
    let mut invalid = create.clone();
    invalid["adapter"]["fixtures"][0]["expected"]["url"] = json!("https://wrong.example/reports");
    let refused = host
        .tools(&alice, serde_json::from_value(invalid).unwrap())
        .await
        .unwrap();
    assert_eq!(refused["state"], "validationFailed");
    assert_eq!(refused["issue"], "fixture_mismatch");
    let drafts: i64 = sqlx::query_scalar("SELECT count(*) FROM zuse_plugin_servers")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        drafts, 0,
        "failed fixture tests must not store an installable draft"
    );
    let created = host
        .tools(&alice, serde_json::from_value(create.clone()).unwrap())
        .await
        .unwrap();
    assert_eq!(created["state"], "readyToConnect");
    assert_eq!(created["connected"], false);
    assert_eq!(created["testsPassed"], 1);
    // A cloud workspace's runtime speaks for its verified creator, not the organization owner.
    let workspace_creator = PluginIdentity {
        tenant: "organization:team".into(),
        subject: "organization:team".into(),
        member: Some("user-alice".into()),
        personal: None,
    };
    let in_chat = host
        .tools(
            &workspace_creator,
            serde_json::from_value(create.clone()).unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(in_chat["pluginId"], created["pluginId"]);
    assert_eq!(in_chat["availableToChat"], false);
    assert!(in_chat["summary"].as_str().unwrap().contains("share"));
    let without_creator = PluginIdentity {
        member: None,
        ..workspace_creator.clone()
    };
    assert!(
        host.tools(
            &without_creator,
            serde_json::from_value(create.clone()).unwrap()
        )
        .await
        .is_err()
    );
    let organization_drafts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM zuse_plugin_servers WHERE tenant_id='organization:team'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        organization_drafts, 0,
        "workspace creation must remain a personal draft"
    );

    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "build fixtures must never mutate the provider"
    );
    assert_eq!(
        host.tools(&alice, serde_json::from_value(create.clone()).unwrap())
            .await
            .unwrap(),
        created,
        "creation retries reconcile an immutable draft"
    );
    assert_eq!(
        host.tools(&alice, PluginToolRequest::List).await.unwrap(),
        json!([])
    );
    let tenant = || PluginTenant {
        id: alice.tenant.clone(),
        kind: "personal".into(),
        name: "Personal".into(),
    };
    let actor = || PluginActor {
        can_manage: true,
        ..Default::default()
    };
    let connect = json!({"action":"connect","tenantId":alice.tenant,"pluginId":created["pluginId"],"label":"Reports","requestId":Uuid::new_v4().to_string(),"apiKey":"Bearer fixture-secret"});
    let result = serde_json::to_value(
        host.request(
            &alice,
            tenant(),
            actor(),
            serde_json::from_value::<PluginRequest>(connect).unwrap(),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(result["state"], "connected", "{result}");
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "activation uses only GET health and local discovery"
    );
    let repeated = host
        .tools(&alice, serde_json::from_value(create.clone()).unwrap())
        .await
        .unwrap();
    assert_eq!(repeated["connected"], true);
    assert_eq!(repeated["availableToChat"], true);
    assert_eq!(repeated["state"], "connected");
    let in_chat = host
        .tools(
            &workspace_creator,
            serde_json::from_value(create.clone()).unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(in_chat["connected"], true);
    assert_eq!(in_chat["availableToChat"], false);
    let search = host
        .tools(
            &alice,
            PluginToolRequest::Search {
                query: "create report".into(),
            },
        )
        .await
        .unwrap();
    let address = search[0]["address"].as_str().unwrap();
    let call = json!({"action":"call","address":address,"arguments":{"title":"Live"}});
    assert!(
        host.tools(&bob, serde_json::from_value(call.clone()).unwrap())
            .await
            .is_err()
    );
    assert!(
        host.tools(
            &alice,
            serde_json::from_value(
                json!({"action":"call","address":address,"arguments":{"title":12}})
            )
            .unwrap()
        )
        .await
        .is_err()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    drop(host);
    let restarted = PluginControl::from_pool(pool.clone(), configuration()).unwrap();
    let returned = restarted
        .tools(&alice, serde_json::from_value(call.clone()).unwrap())
        .await
        .unwrap();
    assert!(returned.to_string().contains("Live"), "{returned}");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    // Editing a definition creates a separate unconnected revision.
    let mut changed = create;
    changed["adapter"]["tools"][0]["description"] = json!("Create a named report");
    let revision = restarted
        .tools(&alice, serde_json::from_value(changed).unwrap())
        .await
        .unwrap();
    assert_ne!(revision["pluginId"], created["pluginId"]);
    assert_eq!(
        restarted
            .tools(&alice, PluginToolRequest::List)
            .await
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        1
    );
    expired.store(true, Ordering::SeqCst);
    assert!(
        restarted
            .tools(&alice, serde_json::from_value(call.clone()).unwrap())
            .await
            .is_err()
    );
    let state: String = sqlx::query_scalar(
        "SELECT state FROM zuse_plugin_connections WHERE tenant_id=$1 AND connection_id=$2",
    )
    .bind(&alice.tenant)
    .bind(result["connectionId"].as_str().unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(state, "needs-auth");
    let remove =
        json!({"action":"removeServer","tenantId":alice.tenant,"pluginId":created["pluginId"]});
    restarted
        .request(
            &alice,
            tenant(),
            actor(),
            serde_json::from_value(remove).unwrap(),
        )
        .await
        .unwrap();
    assert!(
        restarted
            .tools(&alice, serde_json::from_value(call).unwrap())
            .await
            .is_err()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    // Public adapters have no credential slot and need no MCP endpoint probe.
    let public = json!({"action":"createAdapter","name":"Public reports","adapter":{
        "origin":origin,"healthPath":"/public",
        "tools":[
            {"name":"read_public","description":"Read a public report","method":"GET","path":"/public","readOnly":true,"parameters":{}},
            {"name":"delete_public","description":"Delete a public report","method":"DELETE","path":"/public","readOnly":false,"parameters":{}}
        ],
        "fixtures":[
            {"tool":"read_public","arguments":{},"expected":{"url":format!("{origin}/public"),"method":"GET"}},
            {"tool":"delete_public","arguments":{},"expected":{"url":format!("{origin}/public"),"method":"DELETE"}}
        ]
    }});
    let public_request = || serde_json::from_value(public.clone()).unwrap();
    let installed_plugin = restarted
        .tools(&workspace_creator, public_request())
        .await
        .unwrap();
    let installed = restarted.request(&alice,tenant(),actor(),serde_json::from_value(json!({"action":"connect","tenantId":alice.tenant,"pluginId":installed_plugin["pluginId"],"requestId":Uuid::new_v4().to_string(),"label":"Public reports"})).unwrap()).await.unwrap();
    let installed = serde_json::to_value(installed).unwrap();
    assert_eq!(installed["state"], "connected", "{installed}");
    let found = restarted
        .tools(
            &alice,
            PluginToolRequest::Search {
                query: "read_public".into(),
            },
        )
        .await
        .unwrap();
    let read = json!({"action":"call","address":found[0]["address"],"arguments":{}});
    assert!(
        restarted
            .tools(&alice, serde_json::from_value(read.clone()).unwrap())
            .await
            .unwrap()
            .to_string()
            .contains("public")
    );
    restarted.request(&alice,tenant(),actor(),serde_json::from_value(json!({"action":"setEnabled","tenantId":alice.tenant,"connectionId":installed["connectionId"],"enabled":false})).unwrap()).await.unwrap();
    assert!(
        restarted
            .tools(&alice, serde_json::from_value(read).unwrap())
            .await
            .is_err()
    );
    // Explicitly sharing a connected adapter makes it discoverable by the originating chat.
    restarted.request(&alice,tenant(),actor(),serde_json::from_value(json!({"action":"setEnabled","tenantId":alice.tenant,"connectionId":installed["connectionId"],"enabled":true})).unwrap()).await.unwrap();
    let discover = || PluginToolRequest::Search {
        query: "delete_public".into(),
    };
    assert_eq!(
        restarted
            .tools(&workspace_creator, discover())
            .await
            .unwrap(),
        json!([])
    );
    let member = PluginIdentity {
        subject: alice.subject.clone(),
        personal: Some(alice.subject.clone()),
        ..workspace_creator.clone()
    };
    restarted.request(
        &member,
        PluginTenant { id: member.tenant.clone(), kind: "organization".into(), name: "Team".into() },
        PluginActor { membership_id: Some("member-alice".into()), ..Default::default() },
        serde_json::from_value(json!({"action":"share", "tenantId":member.tenant, "connectionId":installed["connectionId"], "label":"Team reports", "signIn":"shared"})).unwrap(),
    ).await.unwrap();
    let found = restarted
        .tools(&workspace_creator, discover())
        .await
        .unwrap();
    assert_eq!(found[0]["owner"], "workspace");
    let shared = restarted
        .tools(&workspace_creator, public_request())
        .await
        .unwrap();
    assert_eq!(shared["availableToChat"], true);
    assert_eq!(shared["connected"], true);
    let delete = json!({"action":"call","address":found[0]["address"],"arguments":{}});
    let response = restarted
        .tools(&workspace_creator, serde_json::from_value(delete).unwrap())
        .await
        .unwrap();
    assert!(response.to_string().contains("deleted"), "{response}");
    drop(restarted);
    server.abort();
    pool.close().await;
    sqlx::raw_sql(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}
