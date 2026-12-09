use super::*;
use axum::{
    Json,
    extract::State,
    http::HeaderMap,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use zuse_cloud::{
    crypto::MasterKey,
    plugins::{PluginConfig, PluginControl, egress::Policy},
};

#[derive(Clone, Default)]
struct Provider {
    origin: String,
    calls: Arc<AtomicUsize>,
    tokens: Arc<AtomicUsize>,
    reject_refresh: Arc<AtomicBool>,
    fail_calls: Arc<AtomicBool>,
    short_lived: Arc<AtomicBool>,
    transient_refresh: Arc<AtomicBool>,
    invalid_init: Arc<AtomicBool>,
    invalid_output: Arc<AtomicUsize>,
    invalid_output_schema: Arc<AtomicBool>,
    looping_catalog: Arc<AtomicBool>,
    catalog_size: Arc<AtomicUsize>,
    catalog_bytes: Arc<AtomicUsize>,
    requests: Arc<AtomicUsize>,
    revocations: Arc<AtomicUsize>,
    require_refresh: Arc<AtomicBool>,
    omit_refresh_token: Arc<AtomicBool>,
    block_refresh: Arc<AtomicBool>,
    refresh_started: Arc<tokio::sync::Notify>,
    release_refresh: Arc<tokio::sync::Notify>,
    streams: Arc<
        std::sync::Mutex<
            std::collections::HashMap<String, tokio::sync::mpsc::UnboundedSender<String>>,
        >,
    >,
}
async fn rpc(
    State(provider): State<Provider>,
    headers: HeaderMap,
    Json(input): Json<Value>,
) -> Response {
    provider.requests.fetch_add(1, Ordering::SeqCst);
    let authorization = headers
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        .unwrap_or_default();
    if provider.reject_refresh.load(Ordering::SeqCst)
        || provider.require_refresh.load(Ordering::SeqCst)
        || !(authorization == "Bearer fixture-secret"
            || authorization.starts_with("Bearer fixture-secret-"))
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if input.get("id").is_none() {
        return StatusCode::ACCEPTED.into_response();
    }
    let result = match input["method"].as_str().unwrap_or_default() {
        "initialize" => {
            if provider.invalid_init.load(Ordering::SeqCst) {
                return Json(json!({"jsonrpc":"2.0","id":input["id"],"result":{}})).into_response();
            }
            json!({"protocolVersion":"2025-06-18", "capabilities":{"tools":{}}, "serverInfo":{"name":"fixture", "version":"1"}})
        }
        "tools/list" => {
            let count = provider.catalog_size.load(Ordering::SeqCst).max(1);
            let tools:Vec<_>=(0..count).map(|i|json!({"name":if count==1{"echo".to_owned()}else{format!("t{i:04}")},"description":if provider.catalog_bytes.load(Ordering::SeqCst)>0 {"x".repeat(provider.catalog_bytes.load(Ordering::SeqCst))}else{"Echo test".into()},"inputSchema":{"type":"object","required":["n"],"properties":{"n":{"type":"integer"}}},"outputSchema":{"type":"object","required":["value"],"properties":{"value":{"type":"string"}}},"annotations":{"readOnlyHint":false}})).collect();
            let mut tools = tools;
            if provider.invalid_output_schema.load(Ordering::SeqCst) {
                tools[0]["outputSchema"] =
                    json!({"type":"object","properties":{"value":{"$ref":"#/missing"}}});
            }
            let mut page = json!({"tools":tools});
            if provider.looping_catalog.load(Ordering::SeqCst) {
                page["nextCursor"] = json!("same");
            }
            page
        }
        "tools/call" => {
            provider.calls.fetch_add(1, Ordering::SeqCst);
            if provider.fail_calls.load(Ordering::SeqCst) {
                return StatusCode::BAD_GATEWAY.into_response();
            }
            if provider.invalid_output.load(Ordering::SeqCst) == 1 {
                json!({"content":"invalid-content","structuredContent":{"value":23}})
            } else if provider.invalid_output.load(Ordering::SeqCst) == 2 {
                json!({"content":[{"type":"text","text":"executed"}],"structuredContent":{"value":23}})
            } else {
                json!({"content":[{"type":"text","text":"executed"}],"structuredContent":{"value":"executed"},"isError":false})
            }
        }
        _ => json!({}),
    };
    Json(json!({"jsonrpc":"2.0", "id":input["id"], "result":result})).into_response()
}
async fn resource(State(p): State<Provider>) -> Json<Value> {
    Json(
        json!({"resource": format!("{}/mcp",p.origin), "authorization_servers":[p.origin], "scopes_supported":["read"]}),
    )
}
async fn metadata(State(p): State<Provider>) -> Json<Value> {
    Json(
        json!({"issuer":p.origin,"authorization_endpoint":format!("{}/authorize",p.origin),"token_endpoint":format!("{}/token",p.origin),"registration_endpoint":format!("{}/register",p.origin),"code_challenge_methods_supported":["S256"],"token_endpoint_auth_methods_supported":["none"],"authorization_response_iss_parameter_supported":true,"revocation_endpoint":format!("{}/revoke",p.origin)}),
    )
}
async fn token(State(p): State<Provider>) -> Response {
    let issued = p.tokens.fetch_add(1, Ordering::SeqCst);
    if p.transient_refresh.load(Ordering::SeqCst) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    if p.reject_refresh.load(Ordering::SeqCst) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"invalid_grant"})),
        )
            .into_response();
    }
    if issued > 0 && p.block_refresh.load(Ordering::SeqCst) {
        p.refresh_started.notify_one();
        p.release_refresh.notified().await;
    }
    p.require_refresh.store(false, Ordering::SeqCst);
    let mut value = json!({"access_token":format!("fixture-secret-{issued}"),"token_type":"Bearer","expires_in":if p.omit_refresh_token.load(Ordering::SeqCst)||p.short_lived.load(Ordering::SeqCst){30}else if issued==0{1}else{3600}});
    if !p.omit_refresh_token.load(Ordering::SeqCst) {
        value["refresh_token"] = json!(format!("refresh-secret-{issued}"));
    }
    Json(value).into_response()
}
async fn revoke(State(p): State<Provider>) -> Json<Value> {
    p.revocations.fetch_add(1, Ordering::SeqCst);
    Json(json!({}))
}
struct SseLifetime {
    provider: Provider,
    id: String,
}
impl Drop for SseLifetime {
    fn drop(&mut self) {
        self.provider.streams.lock().unwrap().remove(&self.id);
    }
}
async fn legacy_sse(State(provider): State<Provider>, headers: HeaderMap) -> Response {
    if headers.get("authorization").and_then(|h| h.to_str().ok()) != Some("Bearer fixture-secret") {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let id = Uuid::new_v4().to_string();
    let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
    sender
        .send(format!(
            "event: endpoint\ndata: {}/sse/messages?sid={id}\n\n",
            provider.origin
        ))
        .unwrap();
    provider.streams.lock().unwrap().insert(id.clone(), sender);
    let lifetime = SseLifetime { provider, id };
    let stream = futures::stream::unfold(
        (receiver, lifetime),
        |(mut receiver, lifetime)| async move {
            receiver.recv().await.map(|event| {
                (
                    Ok::<_, std::convert::Infallible>(event),
                    (receiver, lifetime),
                )
            })
        },
    );
    let mut response = Response::new(Body::from_stream(stream));
    response
        .headers_mut()
        .insert("content-type", "text/event-stream".parse().unwrap());
    response
}
async fn legacy_message(
    State(provider): State<Provider>,
    axum::extract::Query(query): axum::extract::Query<std::collections::HashMap<String, String>>,
    headers: HeaderMap,
    Json(input): Json<Value>,
) -> Response {
    let response = rpc(State(provider.clone()), headers, Json(input.clone())).await;
    if input.get("id").is_some() && response.status() == StatusCode::OK {
        let bytes = to_bytes(response.into_body(), 2_000_000).await.unwrap();
        if let Some(sender) = query
            .get("sid")
            .and_then(|id| provider.streams.lock().unwrap().get(id).cloned())
        {
            let _ = sender.send(format!(
                "event: message\ndata: {}\n\n",
                String::from_utf8_lossy(&bytes)
            ));
        }
    }
    StatusCode::ACCEPTED.into_response()
}
async fn send(
    app: &Router,
    path: &str,
    actor: &str,
    scope: &str,
    input: Value,
) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(path)
                .header("authorization", format!("Bearer {actor}"))
                .header("x-zuse-workspace", scope)
                .header("content-type", "application/json")
                .header("accept", "application/json, text/event-stream")
                .body(Body::from(input.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 2_000_000).await.unwrap();
    (status, serde_json::from_slice(&body).unwrap())
}

#[tokio::test]
#[ignore = "requires isolated localhost PostgreSQL"]
async fn native_plugins_store_credentials_execute_and_isolate_tenants() {
    credentials_execute_and_isolate(false).await;
}

async fn credentials_execute_and_isolate(listen: bool) {
    let (admin, pool, schema) = fixture().await;
    sqlx::raw_sql(zuse_cloud::plugins::MIGRATION)
        .execute(&pool)
        .await
        .unwrap();
    // Migration is safe to apply twice.
    sqlx::raw_sql(zuse_cloud::plugins::MIGRATION)
        .execute(&pool)
        .await
        .unwrap();
    PluginControl::migrate(&pool, &MasterKey::parse(&B64.encode([73; 32])).unwrap())
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let p = Provider {
        origin: format!("http://{}", listener.local_addr().unwrap()),
        calls: Arc::new(AtomicUsize::new(0)),
        tokens: Arc::new(AtomicUsize::new(0)),
        reject_refresh: Arc::new(AtomicBool::new(false)),
        fail_calls: Arc::new(AtomicBool::new(false)),
        ..Default::default()
    };
    let upstream = Router::new()
        .route("/mcp", post(rpc))
        .route("/sse", get(legacy_sse))
        .route("/sse/messages", post(legacy_message))
        .route("/.well-known/oauth-protected-resource/mcp", get(resource))
        .route("/.well-known/oauth-authorization-server", get(metadata))
        .route(
            "/register",
            post(|| async {
                Json(json!({"client_id":"fixture-client","token_endpoint_auth_method":"none"}))
            }),
        )
        .route("/token", post(token))
        .route("/revoke", post(revoke))
        .with_state(p.clone());
    let task = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
    let host = PluginControl::from_pool(
        pool.clone(),
        PluginConfig {
            key: MasterKey::parse(&B64.encode([73; 32])).unwrap(),
            public_origin: "https://api.test.example".parse().unwrap(),
            app_origin: "https://app.test.example".parse().unwrap(),
            policy: Policy::Loopback,
        },
    )
    .unwrap();
    if listen {
        let wakeups = zuse_cloud::db::wake::Wakeups::listen_with(schema_connection(&schema).await)
            .await
            .unwrap();
        host.attach_wakeups(wakeups).await;
    }
    let signing = ed25519_dalek::SigningKey::from_bytes(&[74; 32]);
    let jwk = json!({"kty":"OKP","crv":"Ed25519","d":B64.encode([74;32]),"x":B64.encode(signing.verifying_key().as_bytes())});
    let runtime = Arc::new(zuse_cloud::runtime::RuntimeControl::from_pool(
        pool.clone(),
        MasterKey::parse(&B64.encode([75; 32])).unwrap(),
        zuse_cloud::tickets::TicketSigner::from_jwk(&jwk.to_string(), "https://api.test.example")
            .unwrap(),
    ));
    let app = router(
        AppState {
            store: Store::from_pool(pool.clone()).with_plugin_control(host.clone()),
            identity: Arc::new(TestIdentity),
            organizations_enabled: true,
            organization_ids: Arc::new(vec!["org-team".into()]),
            runtime: Some(runtime),
            gateway: Arc::new(zuse_cloud::gateway::Hub::default()),
        },
        vec![],
    );
    let tenant = "personal:user-alice";
    let add = json!({"action":"addServer","tenantId":tenant,"requestId":Uuid::new_v4().to_string(),"name":"Fixture","url":format!("{}/mcp",p.origin),"apiKey":{"header":"Authorization","value":"Bearer fixture-secret"}});
    let (status, attempt) = send(&app, "/v1/plugins", "alice", "personal", add.clone()).await;
    assert_eq!(status, StatusCode::OK, "{attempt}");
    assert_eq!(attempt["state"], "connected", "{attempt}");
    assert_eq!(
        send(&app, "/v1/plugins", "alice", "personal", add).await.1,
        attempt,
        "idempotent create"
    );
    let connection = attempt["connectionId"].as_str().unwrap();
    let sealed: String = sqlx::query_scalar(
        "SELECT executor_ref FROM zuse_plugin_connections WHERE tenant_id=$1 AND connection_id=$2",
    )
    .bind(tenant)
    .bind(connection)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(!sealed.contains("fixture-secret"));
    let (status, found) = send(
        &app,
        "/v1/plugins/tools",
        "alice",
        "personal",
        json!({"action":"search","query":"echo"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{found}");
    let address = found[0]["address"].as_str().unwrap();
    let call = json!({"action":"call","address":address,"arguments":{"n":1}});
    let (status, result) = send(&app, "/v1/plugins/tools", "alice", "personal", call.clone()).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(result["content"][0]["text"], "executed");
    assert_ne!(
        send(&app, "/v1/plugins/tools", "bob", "personal", call.clone())
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(p.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        send(
            &app,
            "/v1/plugins",
            "bob",
            "personal",
            json!({"action":"list","tenantId":tenant})
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(send(&app,"/v1/plugins","alice","personal",json!({"action":"setEnabled","tenantId":tenant,"connectionId":connection,"enabled":false})).await.0,StatusCode::OK);
    assert_ne!(
        send(&app, "/v1/plugins/tools", "alice", "personal", call)
            .await
            .0,
        StatusCode::OK
    );
    let org_path = "/v1/organization-workspaces/org-team/v1/plugins";
    assert_eq!(
        send(
            &app,
            org_path,
            "member",
            "organization:org-team",
            json!({"action":"list","tenantId":"organization:org-team"})
        )
        .await
        .1["canManage"],
        false
    );
    assert_eq!(send(&app,org_path,"member","organization:org-team",json!({"action":"disconnect","tenantId":"organization:org-team","connectionId":connection})).await.0,StatusCode::FORBIDDEN);
    assert_eq!(
        send(
            &app,
            org_path,
            "admin",
            "personal",
            json!({"action":"list"})
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        send(
            &app,
            org_path,
            "admin",
            "organization:org-team",
            json!({"action":"list","tenantId":tenant})
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );

    // No supplied key makes the fixture challenge OAuth; redeem the callback ticket once.
    let (status,oauth)=send(&app,"/v1/plugins","alice","personal",json!({"action":"addServer","tenantId":tenant,"requestId":Uuid::new_v4().to_string(),"name":"OAuth fixture","url":format!("{}/mcp",p.origin),"returnTo":{"kind":"desktop","port":8976}})).await;
    assert_eq!(status, StatusCode::OK, "{oauth}");
    assert_eq!(oauth["state"], "pending", "{oauth}");
    let auth: reqwest::Url = oauth["authorizationUrl"].as_str().unwrap().parse().unwrap();
    let state = auth
        .query_pairs()
        .find(|(k, _)| k == "state")
        .unwrap()
        .1
        .into_owned();
    assert!(
        auth.query_pairs()
            .any(|(k, v)| k == "code_challenge_method" && v == "S256")
    );
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("state", &state)
        .append_pair("code", "fixture-code")
        .append_pair("iss", &p.origin)
        .finish();
    let target = host.callback(&query).await.unwrap();
    assert_eq!(target.port(), Some(8976));
    assert!(host.callback(&query).await.is_err(), "callback replay");
    let ticket = target
        .query_pairs()
        .find(|(k, _)| k == "plugin_ticket")
        .unwrap()
        .1
        .into_owned();
    let complete = json!({"action":"complete","tenantId":tenant,"ticket":ticket});
    assert_ne!(
        send(&app, "/v1/plugins", "bob", "personal", complete.clone())
            .await
            .0,
        StatusCode::OK
    );
    let (status, result) = send(&app, "/v1/plugins", "alice", "personal", complete.clone()).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(result["state"], "connected", "{result}");
    assert_ne!(
        send(&app, "/v1/plugins", "alice", "personal", complete)
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(p.tokens.load(Ordering::SeqCst), 1, "code exchanged once");
    let oauth_connection = result["connectionId"].as_str().unwrap();
    let (status, result) = send(
        &app,
        "/v1/plugins/tools",
        "alice",
        "personal",
        json!({"action":"search","query":"echo"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(
        p.tokens.load(Ordering::SeqCst),
        2,
        "SDK renewed short-lived grant"
    );
    let credentials: Vec<Vec<u8>> =
        sqlx::query_scalar("SELECT encrypted FROM executor_oauth_grants")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert!(!credentials.is_empty());
    assert!(
        credentials
            .iter()
            .all(|bytes| !String::from_utf8_lossy(bytes).contains("fixture-secret"))
    );

    // Runtime authentication derives its owner from the fenced workspace, ignoring tenant headers.
    use sha2::{Digest, Sha256};
    let runtime_hash: String = Sha256::digest(b"runtime-fixture")
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let at = chrono::Utc::now().timestamp_millis();
    sqlx::query("INSERT INTO zuse_rust_control_owners VALUES('workspace','ws-alice','rust',2,$1)")
        .bind(at)
        .execute(&pool)
        .await
        .unwrap();
    let config = json!({"runtimeGeneration":2,"runtimeRpcProtocol":"zuse-rpc-v1","runtimeCredentialExpiresAtMs":at+60_000,"runtimeBootstrapReceipt":{"workspaceId":"ws-alice","generation":2,"gatewayEpoch":2}});
    sqlx::query("UPDATE api_cloud_workspaces SET runtime_credential_hash=$1,request_config=$2,state='ready',desired_state='ready' WHERE workspace_id='ws-alice'").bind(runtime_hash).bind(&config).execute(&pool).await.unwrap();
    let runtime_path = "/v1/plugins/runtime/ws-alice/tools";
    let (status, list) = send(
        &app,
        runtime_path,
        "runtime-fixture",
        "organization:org-team",
        json!({"action":"list"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(
        list.as_array().unwrap().len(),
        1,
        "Only Alice's enabled OAuth connection"
    );
    assert_eq!(list[0]["connectionId"], oauth_connection);
    assert_eq!(
        send(
            &app,
            runtime_path,
            "alice",
            "personal",
            json!({"action":"list"})
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        send(
            &app,
            "/v1/plugins/runtime/ws-bob/tools",
            "runtime-fixture",
            "personal",
            json!({"action":"list"})
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{runtimeCredentialExpiresAtMs}',$1) WHERE workspace_id='ws-alice'").bind(json!(at-1)).execute(&pool).await.unwrap();
    assert_eq!(
        send(
            &app,
            runtime_path,
            "runtime-fixture",
            "personal",
            json!({"action":"list"})
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=$1,desired_state='deleted' WHERE workspace_id='ws-alice'").bind(config).execute(&pool).await.unwrap();
    assert_eq!(
        send(
            &app,
            runtime_path,
            "runtime-fixture",
            "personal",
            json!({"action":"list"})
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );

    // A failure after the provider receives a mutation must not replay the call.
    p.fail_calls.store(true, Ordering::SeqCst);
    let calls = p.calls.load(Ordering::SeqCst);
    let address = format!(
        "tools.{}.user.{oauth_connection}.echo",
        oauth["pluginId"].as_str().unwrap()
    );
    let (status, result) = send(
        &app,
        "/v1/plugins/tools",
        "alice",
        "personal",
        json!({"action":"call","address":address,"arguments":{"n":1}}),
    )
    .await;
    assert_ne!(status, StatusCode::OK, "{result}");
    assert_eq!(
        p.calls.load(Ordering::SeqCst),
        calls + 1,
        "no mutation retries"
    );
    p.fail_calls.store(false, Ordering::SeqCst);

    p.reject_refresh.store(true, Ordering::SeqCst);
    assert_ne!(
        send(
            &app,
            "/v1/plugins/tools",
            "alice",
            "personal",
            json!({"action":"call","address":address,"arguments":{"n":1}})
        )
        .await
        .0,
        StatusCode::OK
    );
    let state: String = sqlx::query_scalar(
        "SELECT state FROM zuse_plugin_connections WHERE tenant_id=$1 AND connection_id=$2",
    )
    .bind(tenant)
    .bind(oauth_connection)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(state, "needs-auth");
    let (_,pending)=send(&app,"/v1/plugins","alice","personal",json!({"action":"connect","tenantId":tenant,"pluginId":oauth["pluginId"],"requestId":Uuid::new_v4().to_string(),"label":"Expires"})).await;
    assert_eq!(pending["state"], "pending", "{pending}");
    sqlx::query("UPDATE zuse_plugin_attempts SET expires_at=$1 WHERE attempt_id=$2")
        .bind(at - 1)
        .bind(pending["id"].as_str().unwrap())
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(host.sweep().await.unwrap(), 1);
    let (_, cancelled) = send(
        &app,
        "/v1/plugins",
        "alice",
        "personal",
        json!({"action":"poll","tenantId":tenant,"attemptId":pending["id"]}),
    )
    .await;
    assert_eq!(cancelled["state"], "cancelled");
    task.abort();
    pool.close().await;
    sqlx::raw_sql(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
}

/// A separate connection on the test schema, standing in for another process.
async fn schema_connection(schema: &str) -> PgPool {
    let scope = schema.to_owned();
    PgPoolOptions::new()
        .max_connections(1)
        .after_connect(move |connection, _| {
            let scope = scope.clone();
            Box::pin(async move {
                sqlx::query(&format!("SET search_path = {scope}"))
                    .execute(connection)
                    .await?;
                Ok(())
            })
        })
        .connect(&std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap()
}
